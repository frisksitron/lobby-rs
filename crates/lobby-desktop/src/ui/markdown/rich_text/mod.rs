//! Custom [`RichTextElement`] with a shared paint/hit-test layout cache.
//!
//! Text lines are shaped once during layout and cached in an `Rc<RefCell<RichTextLayoutCache>>`
//! shared between `prepaint`, `paint`, link hover/click hit-testing, and drag selection, with
//! zero double text shaping.

mod element;
mod layout;

pub use element::{RichTextElement, RichTextLayoutState, RichTextPrepaintState};

use std::{ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, FocusHandle, Hsla, MouseDownEvent, Pixels, Point,
    ShapedLine, SharedString, Size, TextRun, Window, WrappedLine, point, size,
};

use super::selection::{SelectableBlock, SelectionFormat};

/// Callback invoked when a link inside a Markdown view is clicked.
pub type LinkClickCallback = Rc<dyn Fn(&str, &ClickEvent, &mut Window, &mut App)>;

/// Clickable link byte range inside a block's plain text.
#[derive(Debug, Clone)]
pub struct LinkSpan {
    pub range: Range<usize>,
    pub url: SharedString,
}

/// Inline custom element embedded at a byte range within a rich-text block.
pub struct InlineWidget {
    pub byte_range: Range<usize>,
    pub element: AnyElement,
}

/// One visual piece of a mixed text+widget paragraph.
pub enum InlineSegment {
    Text {
        byte_start: usize,
        text: SharedString,
        runs: Vec<TextRun>,
    },
    Widget {
        byte_range: Range<usize>,
        widget_ix: usize,
    },
}

/// Selection wiring shared across blocks of one [`super::MarkdownView`].
#[derive(Clone)]
pub struct BlockSelection {
    pub view_id: SharedString,
    pub block_ix: usize,
    pub total_blocks: usize,
    pub format: SelectionFormat,
    pub selection_color: Hsla,
    pub all_blocks: Rc<Vec<SelectableBlock>>,
    pub focus_handle: Option<FocusHandle>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct LayoutKey {
    pub(super) wrap_width: Option<Pixels>,
    pub(super) font_size: Pixels,
    pub(super) line_height: Pixels,
}

/// Cached layout for pure wrapped text (no inline custom widgets).
pub(super) struct WrappedTextLayout {
    pub(super) lines: Vec<WrappedLine>,
    pub(super) byte_starts: Vec<usize>,
    pub(super) y_offsets: Vec<Pixels>,
    pub(super) line_height: Pixels,
    pub(super) size: Size<Pixels>,
    pub(super) had_wrap: bool,
}

/// One placed visual piece on a row of a mixed text+widget paragraph.
pub(super) enum PlacedFlowItem {
    Text {
        byte_start: usize,
        byte_end: usize,
        x: Pixels,
        y_offset: Pixels,
        width: Pixels,
        line: Rc<ShapedLine>,
    },
    WrappedText {
        byte_start: usize,
        byte_end: usize,
        x: Pixels,
        y_offset: Pixels,
        line: WrappedLine,
    },
    Widget {
        byte_range: Range<usize>,
        widget_ix: usize,
        x: Pixels,
        y_offset: Pixels,
        size: Size<Pixels>,
    },
}

pub(super) struct PlacedFlowRow {
    pub(super) y: Pixels,
    pub(super) height: Pixels,
    pub(super) items: Vec<PlacedFlowItem>,
}

pub(super) struct MixedFlowLayout {
    pub(super) rows: Vec<PlacedFlowRow>,
    pub(super) line_height: Pixels,
    pub(super) size: Size<Pixels>,
    pub(super) had_wrap: bool,
}

/// Fast-path descriptor when a paragraph is pure text plus a single trailing widget (such as
/// Lobby's `MetaRoom` timestamp spacer): shapes the text in one `shape_text` call instead of
/// splitting every word into individual `shape_line` calls.
#[derive(Clone)]
pub(super) struct TrailingWidgetSpec {
    pub(super) byte_start: usize,
    pub(super) text: SharedString,
    pub(super) runs: Vec<TextRun>,
    pub(super) widget_byte_range: Range<usize>,
    pub(super) widget_ix: usize,
    pub(super) widget_size: Size<Pixels>,
}

/// Pre-shaped atomic token cached once per `font_size` for mixed text+widget paragraphs.
pub(super) enum FlowAtom {
    Newline,
    Text {
        byte_start: usize,
        text: SharedString,
        runs: Vec<TextRun>,
        shaped: Rc<ShapedLine>,
    },
    Widget {
        byte_range: Range<usize>,
        widget_ix: usize,
        size: Size<Pixels>,
    },
}

pub(super) enum CachedMode {
    Empty,
    Wrapped(WrappedTextLayout),
    Mixed(MixedFlowLayout),
}

/// Layout cache shared between `request_layout`, `prepaint`, `paint`, and mouse hit-testing.
pub struct RichTextLayoutCache {
    pub(super) key: Option<LayoutKey>,
    pub(super) mode: CachedMode,
    pub(super) unwrapped_size: Option<(Pixels, Pixels, Size<Pixels>)>,
    pub(super) bounds: Option<Bounds<Pixels>>,
    pub(super) atoms_font_size: Option<Pixels>,
    pub(super) atoms: Vec<FlowAtom>,
    pub(super) widget_sizes: Vec<Size<Pixels>>,
    pub(super) shape_count: usize,
    pub(super) hovered_link: Option<usize>,
    pub(super) last_mouse_down: Option<MouseDownEvent>,
}

impl Default for RichTextLayoutCache {
    fn default() -> Self {
        Self {
            key: None,
            mode: CachedMode::Empty,
            unwrapped_size: None,
            bounds: None,
            atoms_font_size: None,
            atoms: Vec::new(),
            widget_sizes: Vec::new(),
            shape_count: 0,
            hovered_link: None,
            last_mouse_down: None,
        }
    }
}

impl RichTextLayoutCache {
    /// Total number of text shaping passes performed on this cache (should be `1` per layout).
    pub fn shape_count(&self) -> usize {
        self.shape_count
    }

    /// Last prepainted bounds of this block in window coordinates.
    pub fn bounds(&self) -> Option<Bounds<Pixels>> {
        self.bounds
    }

    /// Closest byte index for a window-space `position` (used for drag selection).
    pub fn index_for_position(&self, position: Point<Pixels>, text_len: usize) -> Option<usize> {
        let bounds = self.bounds?;
        let rel = position - bounds.origin;
        if rel.y < Pixels::ZERO {
            return Some(0);
        }
        match &self.mode {
            CachedMode::Empty => Some(0),
            CachedMode::Wrapped(wrapped) => {
                if wrapped.lines.is_empty() {
                    return Some(0);
                }
                let mut chosen = wrapped.lines.len() - 1;
                for (ix, line) in wrapped.lines.iter().enumerate() {
                    let top = wrapped.y_offsets[ix];
                    let h = line.size(wrapped.line_height).height;
                    if rel.y < top + h {
                        chosen = ix;
                        break;
                    }
                }
                let line = &wrapped.lines[chosen];
                let local_y = (rel.y - wrapped.y_offsets[chosen]).max(Pixels::ZERO);
                let local_pt = point(rel.x.max(Pixels::ZERO), local_y);
                let idx = match line.closest_index_for_position(local_pt, wrapped.line_height) {
                    Ok(i) | Err(i) => i,
                };
                Some((wrapped.byte_starts[chosen] + idx).min(text_len))
            }
            CachedMode::Mixed(mixed) => {
                if mixed.rows.is_empty() {
                    return Some(0);
                }
                let row = mixed
                    .rows
                    .iter()
                    .find(|r| rel.y < r.y + r.height)
                    .unwrap_or_else(|| mixed.rows.last().expect("non-empty"));
                let mut best = 0usize;
                for item in &row.items {
                    match item {
                        PlacedFlowItem::Text {
                            byte_start,
                            byte_end,
                            x,
                            width,
                            line,
                            ..
                        } => {
                            if rel.x < *x {
                                return Some((*byte_start).min(text_len));
                            }
                            if rel.x <= *x + *width {
                                let local_x = (rel.x - *x).max(Pixels::ZERO);
                                let idx = line.closest_index_for_x(local_x);
                                return Some((byte_start + idx).min(*byte_end).min(text_len));
                            }
                            best = *byte_end;
                        }
                        PlacedFlowItem::WrappedText {
                            byte_start,
                            byte_end,
                            x,
                            y_offset,
                            line,
                        } => {
                            let local = point(
                                (rel.x - *x).max(Pixels::ZERO),
                                (rel.y - row.y - *y_offset).max(Pixels::ZERO),
                            );
                            let idx =
                                match line.closest_index_for_position(local, mixed.line_height) {
                                    Ok(i) | Err(i) => i,
                                };
                            return Some((byte_start + idx).min(*byte_end).min(text_len));
                        }
                        PlacedFlowItem::Widget {
                            byte_range,
                            x,
                            size,
                            ..
                        } => {
                            if rel.x < *x + size.width / 2. {
                                return Some(byte_range.start.min(text_len));
                            }
                            if rel.x <= *x + size.width {
                                return Some(byte_range.end.min(text_len));
                            }
                            best = byte_range.end;
                        }
                    }
                }
                Some(best.min(text_len))
            }
        }
    }

    /// Strict glyph hit-test for link hover and click (returns `None` outside actual glyph bounds).
    pub fn exact_index_for_position(&self, position: Point<Pixels>) -> Option<usize> {
        let bounds = self.bounds?;
        if !bounds.contains(&position) {
            return None;
        }
        let rel = position - bounds.origin;
        match &self.mode {
            CachedMode::Empty => None,
            CachedMode::Wrapped(wrapped) => {
                for (ix, line) in wrapped.lines.iter().enumerate() {
                    let top = wrapped.y_offsets[ix];
                    let h = line.size(wrapped.line_height).height;
                    if rel.y >= top && rel.y < top + h {
                        let local = point(rel.x, rel.y - top);
                        let local_ix = line.index_for_position(local, wrapped.line_height).ok()?;
                        return Some(wrapped.byte_starts[ix] + local_ix);
                    }
                }
                None
            }
            CachedMode::Mixed(mixed) => {
                let row = mixed
                    .rows
                    .iter()
                    .find(|r| rel.y >= r.y && rel.y < r.y + r.height)?;
                for item in &row.items {
                    match item {
                        PlacedFlowItem::Text {
                            byte_start,
                            x,
                            width,
                            line,
                            ..
                        } => {
                            if rel.x >= *x && rel.x <= *x + *width {
                                let local_ix = line.index_for_x(rel.x - *x)?;
                                return Some(byte_start + local_ix);
                            }
                        }
                        PlacedFlowItem::WrappedText {
                            byte_start,
                            x,
                            y_offset,
                            line,
                            ..
                        } => {
                            let local = point(rel.x - *x, rel.y - row.y - *y_offset);
                            if let Ok(local_ix) = line.index_for_position(local, mixed.line_height)
                            {
                                return Some(byte_start + local_ix);
                            }
                        }
                        PlacedFlowItem::Widget { .. } => {}
                    }
                }
                None
            }
        }
    }

    /// Computes highlight rectangles in window coordinates for a byte `range`.
    pub fn selection_rects(&self, range: Range<usize>) -> Vec<Bounds<Pixels>> {
        if range.is_empty() {
            return Vec::new();
        }
        let Some(bounds) = self.bounds else {
            return Vec::new();
        };
        let mut rects = Vec::new();
        match &self.mode {
            CachedMode::Empty => {}
            CachedMode::Wrapped(wrapped) => {
                for (ix, line) in wrapped.lines.iter().enumerate() {
                    let line_start = wrapped.byte_starts[ix];
                    let line_end = line_start + line.len();
                    let sel_start = range.start.max(line_start);
                    let sel_end = range.end.min(line_end);
                    if sel_start >= sel_end {
                        continue;
                    }
                    let origin = point(bounds.origin.x, bounds.origin.y + wrapped.y_offsets[ix]);
                    push_wrapped_line_rects(
                        line,
                        origin,
                        wrapped.line_height,
                        sel_start - line_start..sel_end - line_start,
                        &mut rects,
                    );
                }
            }
            CachedMode::Mixed(mixed) => {
                for row in &mixed.rows {
                    for item in &row.items {
                        match item {
                            PlacedFlowItem::Text {
                                byte_start,
                                byte_end,
                                x,
                                y_offset,
                                line,
                                ..
                            } => {
                                let s = range.start.max(*byte_start);
                                let e = range.end.min(*byte_end);
                                if s >= e {
                                    continue;
                                }
                                let x0 = line.x_for_index(s - byte_start);
                                let x1 = line.x_for_index(e - byte_start);
                                if x1 > x0 {
                                    rects.push(Bounds::new(
                                        point(
                                            bounds.origin.x + *x + x0,
                                            bounds.origin.y + row.y + *y_offset,
                                        ),
                                        size(x1 - x0, mixed.line_height),
                                    ));
                                }
                            }
                            PlacedFlowItem::WrappedText {
                                byte_start,
                                byte_end,
                                x,
                                y_offset,
                                line,
                            } => {
                                let s = range.start.max(*byte_start);
                                let e = range.end.min(*byte_end);
                                if s >= e {
                                    continue;
                                }
                                push_wrapped_line_rects(
                                    line,
                                    point(
                                        bounds.origin.x + *x,
                                        bounds.origin.y + row.y + *y_offset,
                                    ),
                                    mixed.line_height,
                                    s - byte_start..e - byte_start,
                                    &mut rects,
                                );
                            }
                            PlacedFlowItem::Widget {
                                byte_range,
                                x,
                                y_offset,
                                size: w_size,
                                ..
                            } => {
                                if range.start < byte_range.end && range.end > byte_range.start {
                                    rects.push(Bounds::new(
                                        point(
                                            bounds.origin.x + *x,
                                            bounds.origin.y + row.y + *y_offset,
                                        ),
                                        *w_size,
                                    ));
                                }
                            }
                        }
                    }
                }
            }
        }
        rects
    }
}

pub(super) fn push_wrapped_line_rects(
    line: &WrappedLine,
    origin: Point<Pixels>,
    line_height: Pixels,
    local_range: Range<usize>,
    out: &mut Vec<Bounds<Pixels>>,
) {
    if local_range.is_empty() {
        return;
    }
    // Walk each visual sub-line delimited by `wrap_boundaries`.
    let mut sub_start = 0usize;
    let mut sub_ix = 0usize;
    let total_len = line.len();
    let mut push_sub = |sub_idx: usize, start_b: usize, end_b: usize| {
        let s = local_range.start.max(start_b);
        let e = local_range.end.min(end_b);
        if s >= e {
            return;
        }
        let sub_origin_x = line.unwrapped_layout.x_for_index(start_b);
        let x0 = line.unwrapped_layout.x_for_index(s) - sub_origin_x;
        let x1 = line.unwrapped_layout.x_for_index(e) - sub_origin_x;
        if x1 > x0 {
            out.push(Bounds::new(
                point(origin.x + x0, origin.y + line_height * sub_idx as f32),
                size(x1 - x0, line_height),
            ));
        }
    };
    for boundary in line.wrap_boundaries.iter() {
        let end_b = line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix].index;
        push_sub(sub_ix, sub_start, end_b);
        sub_start = end_b;
        sub_ix += 1;
    }
    push_sub(sub_ix, sub_start, total_len);
}
