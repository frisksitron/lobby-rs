//! Decoded 7TV emote images as GPU `RenderImage`s (supporting multi-frame animated WebP/GIF):
//! one byte-budgeted LRU keyed by 7TV emote ID, shared across Lobbies on this device.
//!
//! All animated copies of an emote synchronize to one shared monotonic clock, and views displaying
//! animated emotes wake on a single coalesced timer set for the earliest next frame change (rather
//! than repainting on every monitor vsync), keeping even hundreds of on-screen emotes smooth.

use std::{
    cell::RefCell,
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
    sync::{Arc, OnceLock},
    time::{Duration, Instant},
};

use gpui_kit::{
    AnyElement, AnyView, App, AppContext as _, Bounds, ContentMask, Context, Corners, Entity,
    EntityId, Global, Hsla, InteractiveElement as _, IntoElement, ObjectFit, ParentElement as _,
    Pixels, Render, RenderImage, SharedString, StyleRefinement, Styled as _, Task, Window, canvas,
    div,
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
/// Minimum coalesced wake-up interval (~60 FPS ceiling across all animated emotes in the window).
const MIN_TICK_MS: u64 = 16;
/// Include emotes due within this slack in the current wake-up so near-aligned timers merge.
const TICK_SLOP: Duration = Duration::from_millis(2);
/// Max emotes expanded inside a single-line reply preview snippet.
const SNIPPET_EMOTES_MAX: usize = 16;
/// Height in design pixels of emotes rendered inside single-line reply previews.
pub const REPLY_EMOTE_HEIGHT: f32 = 16.;
const SNIPPET_PLACEHOLDER_RADIUS: f32 = ui::nested_radius(crate::scale::CONTROL_RADIUS, 3.);

#[derive(Clone)]
struct EmoteFrames {
    image: Arc<RenderImage>,
    cumulative_ms: Arc<[u64]>,
    total_ms: u64,
}

impl EmoteFrames {
    fn frame_at(&self, elapsed_ms: u64) -> (usize, u64) {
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

    fn is_animated(&self) -> bool {
        self.cumulative_ms.len() > 1 && self.total_ms > 0
    }
}

/// Lightweight cached view per animated emote so frame ticks notify only the emote's own entity.
/// Under gpui-fast, `FeedView` splices around these cached gaps instead of rebuilding the feed.
struct AnimatedEmoteView(EmoteFrames);

impl Render for AnimatedEmoteView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        paint_emote_canvas(self.0.clone())
    }
}

/// One decoded 7TV emote ready for GPU rendering, with precomputed cumulative frame timings so
/// synced frame lookup is O(log F) with zero allocations.
#[derive(Clone)]
pub struct EmoteTexture {
    frames: EmoteFrames,
    /// Separate from `EmoteFrames` to avoid a self-referential cycle with `AnimatedEmoteView`.
    view: Option<Entity<AnimatedEmoteView>>,
}

impl EmoteTexture {
    /// Returns `(frame_index, ms_until_next_frame)` for `elapsed_ms` since the shared epoch.
    pub fn frame_at(&self, elapsed_ms: u64) -> (usize, u64) {
        self.frames.frame_at(elapsed_ms)
    }

    pub fn is_animated(&self) -> bool {
        self.frames.is_animated()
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
    for (ix, part) in parts.iter().enumerate() {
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
                        .id(("snippet-emote", ix))
                        .flex_shrink_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .w(u(w))
                        .h(u(h))
                        .mx(u(1.))
                        .child(synced_emote_img(texture))
                        .into_any_element(),
                    Some(EmoteSlot::Loading) => div()
                        .flex_shrink_0()
                        .w(u(w))
                        .h(u(h))
                        .mx(u(1.))
                        .rounded(u(SNIPPET_PLACEHOLDER_RADIUS))
                        .bg(placeholder)
                        .into_any_element(),
                    Some(EmoteSlot::Failed) | None => div()
                        .flex_shrink_0()
                        .whitespace_nowrap()
                        .child(name.clone())
                        .into_any_element(),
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

/// Coalesces emote animation wake-ups across the whole window onto one shared timer capped at
/// [`MIN_TICK_MS`], notifying only the animated emote views whose frame changed. Pauses while
/// Lobby's main window is inactive or the OS reports idle (only that window paints emotes),
/// holding the frame from pause time so unrelated repaints do not step frozen emotes.
struct EmoteTickScheduler {
    pending: HashMap<EntityId, Instant>,
    paused: HashSet<EntityId>,
    timer: Option<(Instant, Task<()>)>,
    last_tick: Option<Instant>,
    window_active: bool,
    os_idle: bool,
    paused_at_ms: Option<u64>,
}

impl Default for EmoteTickScheduler {
    fn default() -> Self {
        Self {
            pending: HashMap::new(),
            paused: HashSet::new(),
            timer: None,
            last_tick: None,
            window_active: true,
            os_idle: false,
            paused_at_ms: None,
        }
    }
}

impl EmoteTickScheduler {
    fn is_paused(&self) -> bool {
        !self.window_active || self.os_idle
    }
}

impl Global for EmoteTickScheduler {}

/// Pauses animated emote ticks while Lobby is not the active window, and wakes any paused views
/// when focus returns (unless OS idle is active).
pub fn set_window_active(active: bool, cx: &mut App) {
    if !cx.has_global::<EmoteTickScheduler>() {
        if active {
            return;
        }
        cx.set_global(EmoteTickScheduler::default());
    }
    cx.global_mut::<EmoteTickScheduler>().window_active = active;
    sync_pause_state(cx);
}

/// Pauses animated emote ticks while the Member's OS session is idle, and wakes any paused views
/// when activity returns (while the window is active).
pub fn set_os_idle(idle: bool, cx: &mut App) {
    if !cx.has_global::<EmoteTickScheduler>() {
        if !idle {
            return;
        }
        cx.set_global(EmoteTickScheduler::default());
    }
    if cx.global::<EmoteTickScheduler>().os_idle == idle {
        return;
    }
    cx.global_mut::<EmoteTickScheduler>().os_idle = idle;
    sync_pause_state(cx);
}

fn is_os_idle(cx: &App) -> bool {
    cx.try_global::<EmoteTickScheduler>()
        .is_some_and(|s| s.os_idle)
}

fn sync_pause_state(cx: &mut App) {
    let to_notify: Vec<EntityId> = {
        let scheduler = cx.global_mut::<EmoteTickScheduler>();
        if scheduler.is_paused() {
            scheduler.paused_at_ms.get_or_insert_with(elapsed_ms);
            scheduler.timer = None;
            let views: Vec<EntityId> = scheduler.pending.drain().map(|(view, _)| view).collect();
            scheduler.paused.extend(views);
            Vec::new()
        } else {
            scheduler.paused_at_ms = None;
            scheduler.last_tick = None;
            scheduler.paused.drain().collect()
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
    let now = Instant::now();
    let due = now + Duration::from_millis(wait_ms.max(1));
    if !cx.has_global::<EmoteTickScheduler>() {
        cx.set_global(EmoteTickScheduler::default());
    }
    {
        let scheduler = cx.global_mut::<EmoteTickScheduler>();
        scheduler.paused_at_ms = None;
        scheduler.paused.remove(&view);
        scheduler
            .pending
            .entry(view)
            .and_modify(|existing| *existing = (*existing).min(due))
            .or_insert(due);
    }
    arm_timer(now, cx);
}

fn arm_timer(now: Instant, cx: &mut App) {
    let wake = {
        let scheduler = cx.global_mut::<EmoteTickScheduler>();
        let Some(earliest) = scheduler.pending.values().copied().min() else {
            scheduler.timer = None;
            return;
        };
        let floor = scheduler
            .last_tick
            .map_or(now, |last| last + Duration::from_millis(MIN_TICK_MS));
        let wake = earliest.max(floor);
        if scheduler.timer.as_ref().is_some_and(|(at, _)| *at <= wake) {
            return;
        }
        wake
    };
    let wait = wake.saturating_duration_since(now);
    let timer = cx.background_executor().timer(wait);
    let task = cx.spawn(async move |cx| {
        timer.await;
        cx.update(fire_due_ticks);
    });
    cx.global_mut::<EmoteTickScheduler>().timer = Some((wake, task));
}

fn fire_due_ticks(cx: &mut App) {
    if !cx.has_global::<EmoteTickScheduler>() {
        return;
    }
    let now = Instant::now();
    let due_views: Vec<EntityId> = {
        let scheduler = cx.global_mut::<EmoteTickScheduler>();
        scheduler.timer = None;
        if scheduler.is_paused() {
            return;
        }
        scheduler.last_tick = Some(now);
        let cutoff = now + TICK_SLOP;
        let mut ready = Vec::new();
        scheduler.pending.retain(|&view, &mut due| {
            if due <= cutoff {
                ready.push(view);
                false
            } else {
                true
            }
        });
        ready
    };
    arm_timer(now, cx);
    for view in due_views {
        cx.notify(view);
    }
}

struct AnimatedEmoteSlot {
    bounds: Bounds<Pixels>,
    mask: ContentMask<Pixels>,
    frames: EmoteFrames,
}

struct RowSlots {
    pass: u64,
    slots: Vec<AnimatedEmoteSlot>,
}

#[derive(Default)]
struct FeedEmoteState {
    pass: u64,
    active_rows: HashSet<u64>,
    by_row: HashMap<u64, RowSlots>,
}

struct ActiveRowSink {
    state: Rc<RefCell<FeedEmoteState>>,
    row_key: u64,
}

thread_local! {
    static EMOTE_LAYER_SINK: RefCell<Option<ActiveRowSink>> = const { RefCell::new(None) };
}

struct AnimatedEmoteLayerView {
    state: Rc<RefCell<FeedEmoteState>>,
}

impl Render for AnimatedEmoteLayerView {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.clone();
        canvas(
            |_, _, _| {},
            move |_, (), window, cx| {
                let state = state.borrow();
                if state.by_row.values().all(|r| r.slots.is_empty()) {
                    return;
                }
                let paused = !window.is_window_active() || is_os_idle(cx);
                let time_ms = if paused {
                    pause_view_tick(window.current_view(), cx)
                } else {
                    elapsed_ms()
                };
                let mut min_wait = u64::MAX;
                for row in state.by_row.values() {
                    for slot in &row.slots {
                        if slot.frames.image.frame_count() == 0 {
                            continue;
                        }
                        let frame_index = if slot.frames.is_animated() && !cx.reduce_motion() {
                            let (idx, rem) = slot.frames.frame_at(time_ms);
                            if !paused {
                                min_wait = min_wait.min(rem);
                            }
                            idx
                        } else {
                            0
                        };
                        let image_bounds = ObjectFit::Contain
                            .get_bounds(slot.bounds, slot.frames.image.size(frame_index));
                        window.with_content_mask(Some(slot.mask), |window| {
                            let _ = window.paint_image(
                                slot.bounds,
                                image_bounds,
                                Corners::default(),
                                slot.frames.image.clone(),
                                frame_index,
                                false,
                            );
                        });
                    }
                }
                if !paused && min_wait != u64::MAX && window.is_visible() {
                    schedule_view_tick(window.current_view(), min_wait, cx);
                }
            },
        )
        .size_full()
    }
}

/// Sibling cached layer mounted directly inside `FeedView` so animated emote ticks splice around
/// `MessageScroller` and `TextViewState` without rebuilding any feed rows.
#[derive(Clone)]
pub struct FeedEmoteLayer {
    state: Rc<RefCell<FeedEmoteState>>,
    view: Entity<AnimatedEmoteLayerView>,
}

impl FeedEmoteLayer {
    pub fn new(cx: &mut App) -> Self {
        let state = Rc::new(RefCell::new(FeedEmoteState::default()));
        let state_c = state.clone();
        let view = cx.new(|_| AnimatedEmoteLayerView { state: state_c });
        Self { state, view }
    }

    /// Starts a new feed render pass, resetting the visible row set and notifying the cached layer
    /// so scrolled or resized emote bounds repaint on the same frame without recording a read
    /// dependency on the layer inside `FeedView`.
    pub fn begin_render(&self, cx: &mut App) {
        {
            let mut state = self.state.borrow_mut();
            state.pass = state.pass.wrapping_add(1);
            state.active_rows.clear();
        }
        cx.notify(self.view.entity_id());
    }

    /// Returns a paint-order wrapper for one visible message row keyed by a content fingerprint.
    /// Retained rows keep their previously collected slots; repainted rows replace theirs; rows
    /// absent from the pass are pruned in [`Self::end_collect`].
    pub fn track_row(&self, key: impl Hash) -> FeedRowEmoteScope {
        let mut hasher = DefaultHasher::new();
        key.hash(&mut hasher);
        let row_key = hasher.finish();
        self.state.borrow_mut().active_rows.insert(row_key);
        FeedRowEmoteScope {
            state: self.state.clone(),
            row_key,
        }
    }

    pub fn end_collect(&self) -> AnyElement {
        let state = self.state.clone();
        canvas(
            |_, _, _| {},
            move |_, (), _, _| {
                EMOTE_LAYER_SINK.with(|sink| {
                    *sink.borrow_mut() = None;
                });
                let mut state = state.borrow_mut();
                let FeedEmoteState {
                    active_rows,
                    by_row,
                    ..
                } = &mut *state;
                by_row.retain(|k, _| active_rows.contains(k));
            },
        )
        .size_0()
        .into_any_element()
    }

    pub fn element(&self) -> AnyElement {
        AnyView::from(self.view.clone())
            .cached(StyleRefinement::default().absolute().inset_0())
            .into_any_element()
    }
}

/// Paint sentinels bracketing one message row so animated emotes inside it register under that
/// row's fingerprint.
#[derive(Clone)]
pub struct FeedRowEmoteScope {
    state: Rc<RefCell<FeedEmoteState>>,
    row_key: u64,
}

impl FeedRowEmoteScope {
    pub fn enter(&self) -> AnyElement {
        let state = self.state.clone();
        let row_key = self.row_key;
        canvas(
            |_, _, _| {},
            move |_, (), _, _| {
                EMOTE_LAYER_SINK.with(|sink| {
                    *sink.borrow_mut() = Some(ActiveRowSink {
                        state: state.clone(),
                        row_key,
                    });
                });
            },
        )
        .size_0()
        .into_any_element()
    }

    pub fn leave(&self) -> AnyElement {
        canvas(
            |_, _, _| {},
            move |_, (), _, _| {
                EMOTE_LAYER_SINK.with(|sink| {
                    *sink.borrow_mut() = None;
                });
            },
        )
        .size_0()
        .into_any_element()
    }
}

fn paint_emote_canvas(frames: EmoteFrames) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, (), window, cx| {
            if frames.image.frame_count() == 0 {
                return;
            }
            if frames.is_animated() && !cx.reduce_motion() {
                let collected = EMOTE_LAYER_SINK.with(|sink| {
                    if let Some(active) = sink.borrow().as_ref() {
                        let mut state = active.state.borrow_mut();
                        let pass = state.pass;
                        let entry =
                            state
                                .by_row
                                .entry(active.row_key)
                                .or_insert_with(|| RowSlots {
                                    pass,
                                    slots: Vec::new(),
                                });
                        if entry.pass != pass {
                            entry.pass = pass;
                            entry.slots.clear();
                        }
                        entry.slots.push(AnimatedEmoteSlot {
                            bounds,
                            mask: window.content_mask(),
                            frames: frames.clone(),
                        });
                        true
                    } else {
                        false
                    }
                });
                if collected {
                    return;
                }
            }
            let frame_index = if frames.is_animated() && !cx.reduce_motion() {
                if window.is_window_active() && !is_os_idle(cx) {
                    let (idx, remaining_ms) = frames.frame_at(elapsed_ms());
                    if window.is_visible() {
                        schedule_view_tick(window.current_view(), remaining_ms, cx);
                    }
                    idx
                } else {
                    let frozen = pause_view_tick(window.current_view(), cx);
                    frames.frame_at(frozen).0
                }
            } else {
                0
            };
            let image_bounds =
                ObjectFit::Contain.get_bounds(bounds, frames.image.size(frame_index));
            let _ = window.paint_image(
                bounds,
                image_bounds,
                Corners::default(),
                frames.image.clone(),
                frame_index,
                false,
            );
        },
    )
    .size_full()
}

/// Renders an [`EmoteTexture`] with all animated instances synchronized to one shared clock.
/// Animated emotes mount as a cached view so frame ticks splice into their parent without
/// rebuilding surrounding feed rows.
pub fn synced_emote_img(texture: EmoteTexture) -> AnyElement {
    if let Some(view) = texture.view {
        return AnyView::from(view)
            .cached(StyleRefinement::default().size_full())
            .into_any_element();
    }
    paint_emote_canvas(texture.frames).into_any_element()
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
            let held = this.lru.clear().into_iter().map(|t| t.frames.image);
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

    pub fn has_evicted(&self) -> bool {
        !self.evicted.is_empty()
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
            Ok(Some((mut texture, weight))) => {
                if texture.is_animated() {
                    let frames = texture.frames.clone();
                    texture.view = Some(cx.new(|_| AnimatedEmoteView(frames)));
                }
                let out = self.lru.insert(id, texture, weight);
                self.evicted.extend(out.into_iter().map(|t| t.frames.image));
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
        frames: EmoteFrames {
            image: Arc::new(RenderImage::new(frames)),
            cumulative_ms: cumulative_ms.into(),
            total_ms,
        },
        view: None,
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
