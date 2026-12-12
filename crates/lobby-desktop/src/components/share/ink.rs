//! Ink over a Screen Share's picture: each Member's strokes in their own colour, fading as the
//! board says, a name tag at the tip of a stroke being drawn, and the pen that turns the pointer
//! on the picture into strokes.

use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    f32::consts::FRAC_1_SQRT_2,
    rc::Rc,
    time::Instant,
};

use rustc_hash::FxHashMap;

use gpui_kit::{
    App, Bounds, CursorStyle, DispatchPhase, Hitbox, HitboxBehavior, Hsla, InteractiveElement as _,
    IntoElement, LineCap, LineJoin, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement as _, Path, PathBuilder, PathStyle, Pixels, Point, SharedString, Size,
    StrokeOptions, Styled as _, TestSupportExt as _, Window, canvas, div, hsla, point, px,
};
use lobby_client::ink::{InkBoard, PenPoint};
use lobby_protocol::{DrawingEpoch, ShareId, StrokeId, UserId};

use super::ink_overlay::InkSpot;
use crate::components::{
    Callback,
    avatar::{IDENTITY_HUES, identity_slot},
};
use crate::kit::oklch;
use crate::scale::u;
use crate::ui::HeldButtons;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PenInput {
    Down(PenPoint),
    Move(PenPoint),
    /// The button came up: where, if this window heard it.
    Up(Option<PenPoint>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct InkAuthor {
    pub name: SharedString,
    pub color: Hsla,
}

/// Every Member who may draw, with their name and ink colour.
pub type InkAuthors = BTreeMap<UserId, InkAuthor>;

/// What a Viewer's canvas shows over a share, and whether the pointer draws on it.
#[derive(Clone)]
pub struct InkLayer {
    pub board: Option<InkBoard>,
    pub authors: InkAuthors,
    /// This Member: their own stroke needs no name tag.
    pub me: Option<UserId>,
    /// Drawing mode: the pointer on the picture draws through this.
    pub pen: Option<Callback<PenInput>>,
    /// The board as it stands at this instant instead of the clock's, so a preview harness can
    /// hold a stroke mid-fade.
    pub at: Option<Instant>,
    /// Where the canvas is in its window, for the Sharer's overlay, which paints this share's
    /// ink in its place.
    pub spot: Option<InkSpot>,
}

/// Which stroke on which share: what a canvas keeps about a stroke from frame to frame is filed
/// under it.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct StrokeKey {
    share: ShareId,
    epoch: DrawingEpoch,
    author: UserId,
    id: StrokeId,
}

/// One stroke as it is painted now, in fractions of the picture.
#[derive(Debug, Clone, PartialEq)]
pub struct InkStroke {
    pub key: StrokeKey,
    pub author: SharedString,
    pub color: Hsla,
    pub opacity: f32,
    pub lifted: bool,
    pub runs: Vec<Vec<Point<f32>>>,
    /// Still being drawn by someone else: their name rides at its tip.
    pub tagged: bool,
}

impl InkLayer {
    pub fn strokes(&self, now: Instant) -> Vec<InkStroke> {
        let Some(board) = &self.board else {
            return Vec::new();
        };
        let fraction = |(x, y): (f32, f32)| point(x / f32::from(u16::MAX), y / f32::from(u16::MAX));
        board
            .strokes(self.at.unwrap_or(now))
            .into_iter()
            .map(|s| {
                let author = self.authors.get(s.author);
                // The tip, where the line has got to between two points, ends the last run.
                let runs: Vec<Vec<Point<f32>>> = s
                    .runs()
                    .map(|run| {
                        let points = run.points.iter().map(|p| (f32::from(p.x), f32::from(p.y)));
                        points.chain(run.tip).map(fraction).collect()
                    })
                    .collect();
                InkStroke {
                    key: StrokeKey {
                        share: board.share(),
                        epoch: board.epoch(),
                        author: s.author.clone(),
                        id: s.id,
                    },
                    author: author.map_or_else(|| s.author.to_string().into(), |a| a.name.clone()),
                    color: author.map_or(UNKNOWN_INK, |a| a.color),
                    opacity: s.opacity,
                    lifted: s.lifted,
                    tagged: !s.lifted && self.me.as_ref() != Some(s.author) && !runs.is_empty(),
                    runs,
                }
            })
            .collect()
    }
}

/// Ink of a Member who has left the Lobby.
const UNKNOWN_INK: Hsla = Hsla {
    h: 0.,
    s: 0.,
    l: 0.85,
    a: 1.,
};

const INK_HUES: usize = IDENTITY_HUES;

fn ink_color(slot: usize) -> Hsla {
    oklch(
        0.74,
        0.17,
        (slot % INK_HUES) as f32 * (360. / INK_HUES as f32),
    )
}

/// Each Member's ink colour: their avatar's hue, or the next one free when another Member took
/// it. Members are placed in name order, so every client gives a Member the same colour.
pub fn ink_authors<'a>(members: impl IntoIterator<Item = (&'a UserId, &'a str)>) -> InkAuthors {
    let mut members: Vec<(&UserId, &str)> = members.into_iter().collect();
    members.sort_by(|a, b| a.1.cmp(b.1).then(a.0.cmp(b.0)));
    let mut taken = [false; INK_HUES];
    members
        .into_iter()
        .map(|(id, name)| {
            let preferred = identity_slot(name);
            let slot = (0..INK_HUES)
                .map(|i| (preferred + i) % INK_HUES)
                .find(|s| !taken[*s])
                .unwrap_or(preferred);
            taken[slot] = true;
            let author = InkAuthor {
                name: name.to_owned().into(),
                color: ink_color(slot),
            };
            (id.clone(), author)
        })
        .collect()
}

/// The line's width as a share of the picture's width, so a drawing keeps its look at every size.
const INK_WIDTH: f32 = 0.005;
const INK_WIDTH_MIN: f32 = 3.;
const INK_WIDTH_MAX: f32 = 7.;
/// How far the dark rim reaches past the line on each side.
const INK_RIM: f32 = 1.;
const RIM_ALPHA: f32 = 0.45;

/// Minimum screen-pixel step between kept intermediate points: suppresses sub-pixel clusters
/// from 16-bit normalization and tip interpolation that otherwise flood GPUI's path cache.
const MIN_POINT_STEP: f32 = 2.0;
/// Maximum perpendicular error (in window pixels) when collapsing nearly-collinear points.
const SIMPLIFY_TOLERANCE: f32 = 0.35;

fn point_dist(a: Point<Pixels>, b: Point<Pixels>) -> f32 {
    let d = a - b;
    f32::from(d.x).hypot(f32::from(d.y))
}

fn point_segment_dist_sq(p: Point<Pixels>, a: Point<Pixels>, b: Point<Pixels>) -> f32 {
    let (px, py) = (f32::from(p.x), f32::from(p.y));
    let (ax, ay) = (f32::from(a.x), f32::from(a.y));
    let (dx, dy) = (f32::from(b.x) - ax, f32::from(b.y) - ay);
    let len_sq = dx * dx + dy * dy;
    let t = if len_sq > 0. {
        (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0., 1.)
    } else {
        0.
    };
    let (ex, ey) = (px - (ax + dx * t), py - (ay + dy * t));
    ex * ex + ey * ey
}

fn simplify_points(points: &[Point<Pixels>]) -> Vec<Point<Pixels>> {
    if points.len() <= 2 {
        return points.to_vec();
    }
    let mut filtered = Vec::with_capacity(points.len());
    filtered.push(points[0]);
    for &p in &points[1..points.len() - 1] {
        if point_dist(p, *filtered.last().expect("pushed first")) >= MIN_POINT_STEP {
            filtered.push(p);
        }
    }
    filtered.push(points[points.len() - 1]);
    if filtered.len() <= 2 {
        return filtered;
    }
    let last = filtered.len() - 1;
    let mut keep = vec![false; filtered.len()];
    keep[0] = true;
    keep[last] = true;
    let tol_sq = SIMPLIFY_TOLERANCE * SIMPLIFY_TOLERANCE;
    let mut stack = vec![(0usize, last)];
    while let Some((start, end)) = stack.pop() {
        if end <= start + 1 {
            continue;
        }
        let (a, b) = (filtered[start], filtered[end]);
        let mut best_idx = 0;
        let mut best_sq = 0.0f32;
        for (idx, &p) in filtered.iter().enumerate().take(end).skip(start + 1) {
            let d = point_segment_dist_sq(p, a, b);
            if d > best_sq {
                best_sq = d;
                best_idx = idx;
            }
        }
        if best_sq > tol_sq {
            keep[best_idx] = true;
            stack.push((start, best_idx));
            stack.push((best_idx, end));
        }
    }
    filtered
        .into_iter()
        .zip(keep)
        .filter_map(|(p, kept)| kept.then_some(p))
        .collect()
}

fn screen_runs(stroke: &InkStroke, bounds: Bounds<Pixels>) -> Vec<Vec<Point<Pixels>>> {
    let at = |p: &Point<f32>| {
        point(
            bounds.origin.x + bounds.size.width * p.x,
            bounds.origin.y + bounds.size.height * p.y,
        )
    };
    let mut raw = Vec::new();
    stroke
        .runs
        .iter()
        .map(|run| {
            raw.clear();
            raw.extend(run.iter().map(at));
            simplify_points(&raw)
        })
        .collect()
}

/// Cap points per path so long strokes stay below GPUI's 16-bit vertex index limit.
const MAX_PATH_POINTS: usize = 256;

fn point_chunks(points: &[Point<Pixels>]) -> impl Iterator<Item = &[Point<Pixels>]> {
    let mut start = 0usize;
    let mut done = points.is_empty();
    std::iter::from_fn(move || {
        if done {
            return None;
        }
        let end = (start + MAX_PATH_POINTS).min(points.len());
        let chunk = &points[start..end];
        if end >= points.len() {
            done = true;
        } else {
            // Share one endpoint between adjacent chunks so round joins meet seamlessly.
            start = end - 1;
        }
        Some(chunk)
    })
}

fn ink_paths(points: &[Point<Pixels>], width: f32) -> Vec<Path> {
    point_chunks(points)
        .filter_map(|chunk| ink_path(chunk, width))
        .collect()
}

fn build_stroke_paths(
    runs: &[Vec<Point<Pixels>>],
    bounds: Bounds<Pixels>,
) -> (Vec<Path>, Vec<Path>) {
    let width = (f32::from(bounds.size.width) * INK_WIDTH).clamp(INK_WIDTH_MIN, INK_WIDTH_MAX);
    let rim_width = width + 2. * INK_RIM;
    let mut rim = Vec::with_capacity(runs.len());
    let mut fill = Vec::with_capacity(runs.len());
    for points in runs {
        rim.extend(ink_paths(points, rim_width));
        fill.extend(ink_paths(points, width));
    }
    (rim, fill)
}

fn reuse_cached_runs(cached: &CachedPaths, runs: &[Vec<Point<Pixels>>], lifted: bool) -> bool {
    if cached.runs == runs {
        return true;
    }
    if lifted || cached.runs.len() != runs.len() {
        return false;
    }
    let Some(last_idx) = runs.len().checked_sub(1) else {
        return true;
    };
    if cached.runs[..last_idx] != runs[..last_idx] {
        return false;
    }
    let (old_run, new_run) = (&cached.runs[last_idx], &runs[last_idx]);
    if old_run.len() != new_run.len() || old_run.is_empty() {
        return false;
    }
    let tip = old_run.len() - 1;
    old_run[..tip] == new_run[..tip] && point_dist(old_run[tip], new_run[tip]) < MIN_POINT_STEP
}

fn paint_stroke(
    stroke: &InkStroke,
    bounds: Bounds<Pixels>,
    cache: &mut FxHashMap<StrokeKey, CachedPaths>,
    window: &mut Window,
) {
    let runs = screen_runs(stroke, bounds);
    let entry = cache.entry(stroke.key.clone());
    let cached = match entry {
        std::collections::hash_map::Entry::Occupied(mut o) => {
            if o.get().bounds != bounds || !reuse_cached_runs(o.get(), &runs, stroke.lifted) {
                let (rim, fill) = build_stroke_paths(&runs, bounds);
                o.insert(CachedPaths {
                    bounds,
                    runs,
                    rim,
                    fill,
                });
            }
            o.into_mut()
        }
        std::collections::hash_map::Entry::Vacant(v) => {
            let (rim, fill) = build_stroke_paths(&runs, bounds);
            v.insert(CachedPaths {
                bounds,
                runs,
                rim,
                fill,
            })
        }
    };
    // The rim shows through the fading colour, so it fades faster: else the line darkens as it
    // goes instead of fading.
    let rim_color = hsla(0., 0., 0., RIM_ALPHA * stroke.opacity * stroke.opacity);
    let fill_color = stroke.color.opacity(stroke.opacity);
    for path in &cached.rim {
        window.paint_path(path.clone(), rim_color);
    }
    for path in &cached.fill {
        window.paint_path(path.clone(), fill_color);
    }
}

/// How far either side of a sharp turn the line is rounded, in line widths.
const CORNER_ROUND: f32 = 2.;

/// A run as a line `width` wide, with round joins and caps. Each point is rounded off with a
/// quadratic curve from halfway along the segment before it to halfway along the one after, so a
/// staircase of pixel steps reads as a slope and a fast curve of few points as a curve. A turn
/// sharper than 60° is rounded only within `CORNER_ROUND` widths of the point, so a corner drawn
/// on purpose stays one. A lone point is a dot. None if the path cannot be built.
fn ink_path(points: &[Point<Pixels>], width: f32) -> Option<Path> {
    let &first = points.first()?;
    let corner = CORNER_ROUND * width;
    // Each segment: its control point if it is a curve, and where it ends.
    let mut segments: Vec<(Option<Point<Pixels>>, Point<Pixels>)> = Vec::new();
    let mut end = first;
    let len = |v: Point<Pixels>| f32::from(v.x).hypot(f32::from(v.y));
    for at in points.windows(3) {
        let here = at[1];
        let (back, on) = (at[0] - here, at[2] - here);
        let (back_len, on_len) = (len(back), len(on));
        let dot = f32::from(back.x) * f32::from(on.x) + f32::from(back.y) * f32::from(on.y);
        // The cosine of the turn: NaN where two points coincide, which counts as gentle.
        let sharp = -dot / (back_len * on_len) < 0.5;
        let toward = |v: Point<Pixels>, len: f32| {
            let cut = if sharp {
                (len / 2.).min(corner)
            } else {
                len / 2.
            };
            here + v * if len > 0. { cut / len } else { 0. }
        };
        let (from, to) = (toward(back, back_len), toward(on, on_len));
        if len(from - end) > 0.01 {
            segments.push((None, from));
        }
        segments.push((Some(here), to));
        end = to;
    }
    // For a lone point an empty segment, which the round cap turns into a dot.
    segments.push((None, points[points.len() - 1]));
    let style = StrokeOptions {
        line_width: width,
        line_cap: LineCap::Round,
        line_join: LineJoin::Round,
        ..StrokeOptions::default()
    };
    let mut path = PathBuilder::stroke(px(width)) // px: the line's width in window pixels
        .with_style(PathStyle::Stroke(style));
    path.move_to(first);
    for &(ctrl, to) in &segments {
        match ctrl {
            Some(ctrl) => path.curve_to(to, ctrl),
            None => path.line_to(to),
        }
    }
    path.build().ok()
}

/// Per-canvas state kept across frames: where name tags hang, and tessellated stroke paths so
/// fading strokes do not re-tessellate on every animation frame.
#[derive(Clone, Default)]
pub struct InkTags {
    tags: Rc<RefCell<FxHashMap<StrokeKey, Tag>>>,
    paths: Rc<RefCell<FxHashMap<StrokeKey, CachedPaths>>>,
}

impl InkTags {
    pub fn clear(&self) {
        self.tags.borrow_mut().clear();
        self.paths.borrow_mut().clear();
    }
}

struct CachedPaths {
    bounds: Bounds<Pixels>,
    runs: Vec<Vec<Point<Pixels>>>,
    rim: Vec<Path>,
    fill: Vec<Path>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Tag {
    /// The side it leans to off the tip: right of it, and below it.
    lean: Option<(bool, bool)>,
    /// Where it last hung, which differs from the lean at the picture's edges.
    side: Option<(bool, bool)>,
    /// As last laid out.
    size: Option<Size<Pixels>>,
}

/// The name of the Member drawing, in their colour, off the tip of their stroke. It leans across
/// the line ([`lean`]) and keeps to that side while it fits, so it does not jump about as the
/// line wavers. Until the tag has been laid out once its size is unknown, so it is not shown
/// yet: the `bool` says whether it is.
fn name_tag(
    stroke: &InkStroke,
    area: Size<Pixels>,
    tags: &InkTags,
    _cx: &App,
) -> Option<(impl IntoElement + use<>, bool)> {
    let (w, h) = (f32::from(area.width), f32::from(area.height));
    let run: Vec<(f32, f32)> = stroke
        .runs
        .last()?
        .iter()
        .map(|p| (p.x * w, p.y * h))
        .collect();
    let tip = *run.last()?;
    let (at, shown) = {
        let mut all = tags.tags.borrow_mut();
        let tag = all.entry(stroke.key.clone()).or_default();
        let leant = lean(tag.lean, heading(&run), tip, (w, h));
        if leant != tag.lean {
            tag.side = None;
        }
        tag.lean = leant;
        let lean = leant?;
        let size = tag.size.unwrap_or_default();
        let (tw, th) = (f32::from(size.width), f32::from(size.height));
        let had = tag.side;
        let (right, x) = tag_axis(lean.0, had.map(|s| s.0), tip.0, tw, w);
        let (below, y) = tag_axis(lean.1, had.map(|s| s.1), tip.1, th, h);
        let shown = tag.size.is_some();
        if shown {
            tag.side = Some((right, below));
        }
        ((x, y), shown)
    };
    let (tags, key) = (tags.clone(), stroke.key.clone());
    let measure = canvas(
        move |bounds, _, _| {
            if let Some(tag) = tags.tags.borrow_mut().get_mut(&key) {
                tag.size = Some(bounds.size);
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full();
    let tag = div()
        .id(SharedString::from(format!("ink-tag-{}", stroke.author)))
        .absolute()
        .left(px(at.0)) // px: placed in window pixels, like the picture
        .top(px(at.1)) // px: placed in window pixels, like the picture
        .max_w(u(TAG_MAX_W))
        .px_1p5()
        .rounded(u(crate::scale::CONTROL_RADIUS))
        .bg(stroke.color)
        .text_xs()
        .text_color(hsla(0., 0., 0.08, 1.))
        .truncate()
        .opacity(if shown { 1. } else { 0. })
        .child(stroke.author.clone())
        .child(measure);
    Some((tag.test_support(), shown))
}

/// Where the line ending at the last of `run` is heading, as a unit vector: from the last point
/// at least `TAG_HEADING` back, so the jitter of a hand does not turn it. None for a line not
/// that long yet.
fn heading(run: &[(f32, f32)]) -> Option<(f32, f32)> {
    let tip = *run.last()?;
    run.iter().rev().find_map(|p| {
        let (dx, dy) = (tip.0 - p.0, tip.1 - p.1);
        let len = dx.hypot(dy);
        (len >= TAG_HEADING).then_some((dx / len, dy / len))
    })
}

/// How a tag at `tip` in the picture's `area` leans, right and below: across the line's heading
/// toward the middle of the picture, and a little behind the pen, so it covers neither the line
/// drawn nor the way ahead. It keeps the lean it `had` until the line turns to run within 30° of
/// it, ahead or behind, so it moves at a corner or round a loop, never as the line wavers. With
/// no heading yet a tag has no lean and is not shown.
fn lean(
    had: Option<(bool, bool)>,
    heading: Option<(f32, f32)>,
    tip: (f32, f32),
    area: (f32, f32),
) -> Option<(bool, bool)> {
    let Some((hx, hy)) = heading else {
        return had;
    };
    let sign = |after: bool| if after { 1. } else { -1. };
    if let Some((right, below)) = had
        && (sign(right) * hx + sign(below) * hy).abs() * FRAC_1_SQRT_2 <= TAG_ALONG
    {
        return had;
    }
    let inward = (area.0 / 2. - tip.0, area.1 / 2. - tip.1);
    let (ax, ay) = if inward.0 * -hy + inward.1 * hx >= 0. {
        (-hy, hx)
    } else {
        (hy, -hx)
    };
    Some((ax - hx / 2. > 0., ay - hy / 2. > 0.))
}

/// How far back from the tip the line's heading is taken.
const TAG_HEADING: f32 = 24.;
/// cos 30°: a tag whose lean lies this close to the line's heading, or the opposite way, is on
/// the line. A tag just leant lies at least 45° off it.
const TAG_ALONG: f32 = 0.866;

/// Where a tag `len` long starts on one axis of a picture `room` long, hung off the tip at `tip`:
/// after it (`true`) or before it. It keeps the side it `had` while that fits, flips when only
/// the other side fits, and goes back to `prefer` once that fits with room to spare. Where
/// neither side fits it stays inside the picture as far as it can.
fn tag_axis(prefer: bool, had: Option<bool>, tip: f32, len: f32, room: f32) -> (bool, f32) {
    let start = |after: bool| {
        if after {
            tip + TAG_GAP
        } else {
            tip - TAG_GAP - len
        }
    };
    let fits = |after: bool, spare: f32| {
        let at = start(after);
        at >= spare && at + len <= room - spare
    };
    let mut after = had.unwrap_or(prefer);
    if after != prefer && fits(prefer, TAG_SPARE) {
        after = prefer;
    } else if !fits(after, 0.) && fits(!after, 0.) {
        after = !after;
    }
    (after, start(after).min(room - len).max(0.))
}

/// Off the tip, in window pixels like the picture.
const TAG_GAP: f32 = 6.;
/// How much room a flipped tag needs on its first side before it goes back.
const TAG_SPARE: f32 = 16.;
const TAG_MAX_W: f32 = 120.;

/// The canvas over the fitted picture, `size` in window pixels. With a pen it takes the pointer:
/// a press on the picture puts the pen down and the stroke follows the pointer, kept to the
/// picture's edges, until the button comes up anywhere. `pressing` outlives the frame. Each
/// frame it lays out, the canvas writes its place to `spot`. `tags` outlives the frame too.
pub fn ink_canvas(
    strokes: Vec<InkStroke>,
    size: Size<Pixels>,
    pen: Option<Callback<PenInput>>,
    pressing: Rc<Cell<bool>>,
    spot: Option<InkSpot>,
    tags: &InkTags,
    cx: &App,
) -> impl IntoElement + use<> {
    tags.tags
        .borrow_mut()
        .retain(|key, _| strokes.iter().any(|s| s.tagged && &s.key == key));
    tags.paths
        .borrow_mut()
        .retain(|key, _| strokes.iter().any(|s| &s.key == key));
    let paths_cache = tags.paths.clone();
    let mut hidden = false;
    let tags: Vec<_> = strokes
        .iter()
        .filter(|s| s.tagged)
        .filter_map(|s| name_tag(s, size, tags, cx))
        .map(|(tag, shown)| {
            hidden |= !shown;
            tag
        })
        .collect();
    let drawing = pen.is_some();
    let surface = canvas(
        move |bounds, window, _| {
            // A tag shows once it has been laid out: the next frame.
            if hidden {
                window.request_animation_frame();
            }
            if let Some(spot) = &spot {
                spot.set(Some(bounds));
            }
            drawing.then(|| window.insert_hitbox(bounds, HitboxBehavior::Normal))
        },
        move |bounds, hitbox: Option<Hitbox>, window, _| {
            let mut cache = paths_cache.borrow_mut();
            for stroke in &strokes {
                paint_stroke(stroke, bounds, &mut cache, window);
            }
            if let (Some(pen), Some(hitbox)) = (pen, hitbox) {
                listen(pen, pressing, bounds, hitbox, window);
            }
        },
    )
    .size_full();
    div()
        .id("ink-canvas")
        .absolute()
        .inset_0()
        .child(surface)
        .children(tags)
        .test_support()
}

const INK_PRESS_KEY: &str = "ink-pen";

fn listen(
    pen: Callback<PenInput>,
    pressing: Rc<Cell<bool>>,
    bounds: Bounds<Pixels>,
    hitbox: Hitbox,
    window: &mut Window,
) {
    window.set_cursor_style(CursorStyle::Crosshair, &hitbox);
    let on_picture = move |at: Point<Pixels>| {
        let p = at - bounds.origin;
        PenPoint::new(p.x / bounds.size.width, p.y / bounds.size.height)
    };
    let (down_pen, down_pressing) = (pen.clone(), pressing.clone());
    window.on_mouse_event(
        move |e: &MouseDownEvent, phase, window: &mut Window, cx: &mut App| {
            if phase == DispatchPhase::Bubble
                && e.button == MouseButton::Left
                && hitbox.is_hovered(window)
            {
                down_pressing.set(true);
                let cancel_pen = down_pen.clone();
                let cancel_pressing = down_pressing.clone();
                HeldButtons::on_cancel(
                    INK_PRESS_KEY,
                    move |window, cx| {
                        if cancel_pressing.replace(false) {
                            cancel_pen(PenInput::Up(None), window, cx);
                        }
                    },
                    window,
                    cx,
                );
                down_pen(PenInput::Down(on_picture(e.position)), window, cx);
            }
        },
    );
    let (move_pen, move_pressing) = (pen.clone(), pressing.clone());
    window.on_mouse_event(
        move |e: &MouseMoveEvent, phase, window: &mut Window, cx: &mut App| {
            if phase != DispatchPhase::Bubble || !move_pressing.get() {
                return;
            }
            let still_held = e.pressed_button == Some(MouseButton::Left)
                && HeldButtons::is_button_held(MouseButton::Left, window, cx).unwrap_or(true);
            if still_held {
                move_pen(PenInput::Move(on_picture(e.position)), window, cx);
            } else if move_pressing.replace(false) {
                // The button came up where this window did not hear it.
                HeldButtons::clear_cancel(INK_PRESS_KEY, window, cx);
                move_pen(PenInput::Up(None), window, cx);
            }
        },
    );
    window.on_mouse_event(
        move |e: &MouseUpEvent, phase, window: &mut Window, cx: &mut App| {
            if phase == DispatchPhase::Bubble
                && e.button == MouseButton::Left
                && pressing.replace(false)
            {
                HeldButtons::clear_cancel(INK_PRESS_KEY, window, cx);
                pen(PenInput::Up(Some(on_picture(e.position))), window, cx);
            }
        },
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scribble_as_long_as_a_board_holds_is_painted_whole() {
        let points = 0..lobby_client::ink::BOARD_POINTS_MAX;
        let zigzag = points
            .clone()
            .map(|i| point(px(i as f32 * 0.5), px(if i % 2 == 0 { 0. } else { 3000. })));
        // Wide loops of long, gently turning steps: every point a long curve.
        let loops = points.map(|i| {
            let turn = i as f32 * 10f32.to_radians();
            point(px(1500. * turn.cos()), px(1500. * turn.sin()))
        });
        let width = INK_WIDTH_MAX + 2. * INK_RIM;
        for scribble in [zigzag.collect::<Vec<_>>(), loops.collect()] {
            let expected = point_chunks(&scribble).count();
            assert!(expected > 1);
            assert_eq!(ink_paths(&scribble, width).len(), expected);
        }
    }

    #[test]
    fn long_stroke_chunks_into_overlapping_paths() {
        let long: Vec<Point<Pixels>> = (0..700)
            .map(|i| {
                let t = i as f32 * 0.15;
                point(px(i as f32 * 2.), px(100. + 40. * t.sin()))
            })
            .collect();
        let chunks: Vec<&[Point<Pixels>]> = point_chunks(&long).collect();
        assert_eq!(chunks.len(), 3);
        assert_eq!(chunks[0].len(), MAX_PATH_POINTS);
        assert_eq!(chunks[1].len(), MAX_PATH_POINTS);
        assert_eq!(chunks[2].len(), 700 - 2 * (MAX_PATH_POINTS - 1));
        for pair in chunks.windows(2) {
            assert_eq!(pair[0].last(), pair[1].first());
        }

        let bounds = Bounds::new(point(px(0.), px(0.)), gpui_kit::size(px(800.), px(600.)));
        let (rim, fill) = build_stroke_paths(&[long], bounds);
        assert_eq!(rim.len(), 3);
        assert_eq!(fill.len(), 3);
    }

    #[gpui_kit::test]
    fn deactivating_window_mid_stroke_lifts_the_pen(cx: &mut gpui_kit::TestAppContext) {
        use gpui_kit::{AppContext as _, Modifiers, Render, VisualTestContext, base::Root, size};

        struct CanvasHost {
            pen: Callback<PenInput>,
            pressing: Rc<Cell<bool>>,
            tags: InkTags,
        }

        impl Render for CanvasHost {
            fn render(
                &mut self,
                _: &mut Window,
                cx: &mut gpui_kit::Context<Self>,
            ) -> impl IntoElement {
                let area = size(px(200.), px(200.));
                div()
                    .relative()
                    .w(area.width)
                    .h(area.height)
                    .child(ink_canvas(
                        Vec::new(),
                        area,
                        Some(self.pen.clone()),
                        self.pressing.clone(),
                        None,
                        &self.tags,
                        cx,
                    ))
            }
        }

        struct Empty;
        impl Render for Empty {
            fn render(
                &mut self,
                _: &mut Window,
                _: &mut gpui_kit::Context<Self>,
            ) -> impl IntoElement {
                div()
            }
        }

        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::ui::init(cx);
        });
        let events: Rc<RefCell<Vec<PenInput>>> = Rc::default();
        let recorded = events.clone();
        let pen: Callback<PenInput> = Rc::new(move |input, _, _| recorded.borrow_mut().push(input));
        let pressing = Rc::new(Cell::new(false));
        let host_pressing = pressing.clone();
        let window = cx.add_window(|window, cx| {
            let view = cx.new(|_| CanvasHost {
                pen,
                pressing: host_pressing,
                tags: InkTags::default(),
            });
            Root::new(view, window, cx)
        });
        {
            let mut visual = VisualTestContext::from_window(window.into(), cx);
            visual.update(|window, cx| {
                window.activate_window();
                window.draw(cx).clear(cx);
            });
            visual.simulate_mouse_down(
                point(px(50.), px(50.)),
                MouseButton::Left,
                Modifiers::default(),
            );
        }
        assert!(pressing.get());
        assert_eq!(events.borrow().len(), 1);
        assert!(matches!(events.borrow()[0], PenInput::Down(_)));

        // Focus moves to another window mid-stroke: the press guard lifts the pen immediately.
        let other = cx.add_window(|_, _| Empty);
        cx.update_window(other.into(), |_, window, _| window.activate_window())
            .unwrap();
        cx.run_until_parked();

        assert!(!pressing.get());
        assert_eq!(events.borrow().len(), 2);
        assert_eq!(events.borrow()[1], PenInput::Up(None));
    }

    #[test]
    fn sub_pixel_clusters_collapse_while_preserving_corners_and_endpoints() {
        let straight: Vec<_> = (0..200)
            .map(|i| point(px(10. + i as f32 * 0.4), px(20.)))
            .collect();
        let simplified = simplify_points(&straight);
        assert_eq!(simplified, vec![straight[0], *straight.last().unwrap()]);

        let corner = vec![
            point(px(0.), px(0.)),
            point(px(50.), px(0.)),
            point(px(100.), px(0.)),
            point(px(100.), px(50.)),
            point(px(100.), px(100.)),
        ];
        assert_eq!(
            simplify_points(&corner),
            vec![
                point(px(0.), px(0.)),
                point(px(100.), px(0.)),
                point(px(100.), px(100.)),
            ]
        );

        let dot = vec![point(px(42.), px(17.))];
        assert_eq!(simplify_points(&dot), dot);
    }

    const AREA: (f32, f32) = (400., 300.);

    fn side(heading: (f32, f32), tip: (f32, f32)) -> Option<(bool, bool)> {
        lean(None, Some(heading), tip, AREA)
    }

    #[test]
    fn a_tag_leans_across_the_line_toward_the_middle_and_behind_the_pen() {
        let run = [(100., 100.), (110., 105.), (115., 110.)];
        assert_eq!(heading(&run), None, "too short for a heading");
        assert_eq!(lean(None, heading(&run), (115., 110.), AREA), None);
        let run = [(50., 50.), (60., 50.), (100., 50.)];
        assert_eq!(heading(&run), Some((1., 0.)));
        // Rightward near the top: below the line, behind the pen.
        assert_eq!(side((1., 0.), (100., 50.)), Some((false, true)));
        // Down and right on the left: above and to the right, clear of the line and its way.
        let down_right = (FRAC_1_SQRT_2, FRAC_1_SQRT_2);
        assert_eq!(side(down_right, (80., 80.)), Some((true, false)));
        // Up and right from low in the middle: above and to the left.
        assert_eq!(side((0.756, -0.654), (272., 180.)), Some((false, false)));
    }

    #[test]
    fn a_tag_keeps_its_lean_as_the_line_wavers_and_moves_when_a_corner_puts_it_on_the_line() {
        let had = side((1., 0.), (100., 50.));
        let (cos, sin) = (15f32.to_radians().cos(), 15f32.to_radians().sin());
        for wavered in [(cos, sin), (cos, -sin)] {
            assert_eq!(lean(had, Some(wavered), (110., 50.), AREA), had);
        }
        assert_eq!(lean(had, None, (110., 50.), AREA), had);
        // Up and right, then a corner down and right: the line would run under the tag.
        let had = side((0.756, -0.654), (272., 180.));
        let down_right = (FRAC_1_SQRT_2, FRAC_1_SQRT_2);
        assert_eq!(
            lean(had, Some(down_right), (320., 216.), AREA),
            Some((false, true))
        );
    }

    /// A tag 40 px long on a picture 400 px across.
    fn place(prefer: bool, had: Option<bool>, tip: f32) -> (bool, f32) {
        tag_axis(prefer, had, tip, 40., 400.)
    }

    #[test]
    fn a_tag_starts_on_the_side_toward_the_middle_and_flips_only_at_the_edge() {
        assert_eq!(place(true, None, 100.), (true, 106.));
        assert_eq!(place(false, None, 300.), (false, 254.));
        assert_eq!(place(true, Some(true), 354.), (true, 360.));
        assert_eq!(place(true, Some(true), 355.), (false, 309.));
    }

    #[test]
    fn a_tip_that_jitters_at_the_edge_flips_the_tag_once_and_not_back() {
        let mut had = None;
        let mut flips = 0;
        for i in 0..20 {
            let tip = if i % 2 == 0 { 354. } else { 356. };
            let (side, _) = place(true, had, tip);
            if had.is_some_and(|had| had != side) {
                flips += 1;
            }
            had = Some(side);
        }
        assert_eq!((had, flips), (Some(false), 1));
    }

    #[test]
    fn a_flipped_tag_goes_back_once_its_side_has_room_to_spare() {
        assert_eq!(place(true, Some(false), 340.), (false, 294.));
        assert_eq!(place(true, Some(false), 338.), (true, 344.));
    }

    #[test]
    fn a_tag_that_fits_on_neither_side_stays_inside_the_picture() {
        assert_eq!(tag_axis(true, None, 50., 120., 100.), (true, 0.));
        assert_eq!(tag_axis(false, None, 50., 80., 100.), (false, 0.));
        assert_eq!(tag_axis(true, None, 30., 80., 100.), (true, 20.));
    }
}
