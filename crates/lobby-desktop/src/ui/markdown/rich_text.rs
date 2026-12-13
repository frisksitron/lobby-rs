//! Custom [`RichTextElement`] with a shared paint/hit-test layout cache.
//!
//! Text lines are shaped once during layout and cached in an `Rc<RefCell<RichTextLayoutCache>>`
//! shared between `prepaint`, `paint`, link hover/click hit-testing, and drag selection, with
//! zero double text shaping.

use std::{
    cell::{Cell, RefCell},
    ops::Range,
    panic::Location,
    rc::Rc,
};

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ClickEvent, Corners, CursorStyle, DispatchPhase,
    Element, ElementId, FocusHandle, GlobalElementId, Hitbox, HitboxBehavior, Hsla,
    InspectorElementId, LayoutId, MouseButton, MouseClickEvent, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Pixels, Point, Refineable as _, ShapedLine, SharedString, Size, Style,
    StyleRefinement, Styled, TextAlign, TextRun, UnderlineStyle, Window, WrappedLine, fill, point,
    px, size,
};

use super::selection::{
    DocPoint, SelectableBlock, SelectionFormat, SelectionStore, clamp_char_boundary, word_range_at,
};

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
struct LayoutKey {
    wrap_width: Option<Pixels>,
    font_size: Pixels,
    line_height: Pixels,
}

/// Cached layout for pure wrapped text (no inline custom widgets).
struct WrappedTextLayout {
    lines: Vec<WrappedLine>,
    byte_starts: Vec<usize>,
    y_offsets: Vec<Pixels>,
    line_height: Pixels,
    size: Size<Pixels>,
    had_wrap: bool,
}

/// One placed visual piece on a row of a mixed text+widget paragraph.
enum PlacedFlowItem {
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

struct PlacedFlowRow {
    y: Pixels,
    height: Pixels,
    items: Vec<PlacedFlowItem>,
}

struct MixedFlowLayout {
    rows: Vec<PlacedFlowRow>,
    line_height: Pixels,
    size: Size<Pixels>,
    had_wrap: bool,
}

/// Fast-path descriptor when a paragraph is pure text plus a single trailing widget (such as
/// Lobby's `MetaRoom` timestamp spacer): shapes the text in one `shape_text` call instead of
/// splitting every word into individual `shape_line` calls.
#[derive(Clone)]
struct TrailingWidgetSpec {
    byte_start: usize,
    text: SharedString,
    runs: Vec<TextRun>,
    widget_byte_range: Range<usize>,
    widget_ix: usize,
    widget_size: Size<Pixels>,
}

/// Pre-shaped atomic token cached once per `font_size` for mixed text+widget paragraphs.
enum FlowAtom {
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

enum CachedMode {
    Empty,
    Wrapped(WrappedTextLayout),
    Mixed(MixedFlowLayout),
}

/// Layout cache shared between `request_layout`, `prepaint`, `paint`, and mouse hit-testing.
pub struct RichTextLayoutCache {
    key: Option<LayoutKey>,
    mode: CachedMode,
    unwrapped_size: Option<(Pixels, Pixels, Size<Pixels>)>,
    bounds: Option<Bounds<Pixels>>,
    atoms_font_size: Option<Pixels>,
    atoms: Vec<FlowAtom>,
    widget_sizes: Vec<Size<Pixels>>,
    shape_count: usize,
    hovered_link: Option<usize>,
    last_mouse_down: Option<MouseDownEvent>,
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

fn push_wrapped_line_rects(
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

/// Custom rich-text element with single-pass shared layout caching, inline custom widgets,
/// clickable hover-underlined links, inline-code pills, and drag selection.
pub struct RichTextElement {
    id: Option<ElementId>,
    text: SharedString,
    runs: Vec<TextRun>,
    segments: Vec<InlineSegment>,
    widgets: Vec<InlineWidget>,
    links: Vec<LinkSpan>,
    inline_code_ranges: Vec<Range<usize>>,
    inline_code_bg: Option<Hsla>,
    inline_code_radius: Pixels,
    link_color: Hsla,
    style: StyleRefinement,
    selection: Option<BlockSelection>,
    on_link_click: Option<LinkClickCallback>,
    cache: Rc<RefCell<RichTextLayoutCache>>,
    wrap_text: bool,
}

impl RichTextElement {
    pub fn new(text: impl Into<SharedString>, runs: Vec<TextRun>) -> Self {
        Self {
            id: None,
            text: text.into(),
            runs,
            segments: Vec::new(),
            widgets: Vec::new(),
            links: Vec::new(),
            inline_code_ranges: Vec::new(),
            inline_code_bg: None,
            inline_code_radius: px(4.), // px: default pill corner radius
            link_color: gpui::hsla(0.72, 0.9, 0.84, 1.),
            style: StyleRefinement::default(),
            selection: None,
            on_link_click: None,
            cache: Rc::new(RefCell::new(RichTextLayoutCache::default())),
            wrap_text: true,
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn with_cache(mut self, cache: Rc<RefCell<RichTextLayoutCache>>) -> Self {
        self.cache = cache;
        self
    }

    pub fn links(mut self, links: Vec<LinkSpan>, link_color: Hsla) -> Self {
        self.links = links;
        self.link_color = link_color;
        self
    }

    pub fn inline_code(
        mut self,
        ranges: Vec<Range<usize>>,
        bg: Option<Hsla>,
        radius: Pixels,
    ) -> Self {
        self.inline_code_ranges = ranges;
        self.inline_code_bg = bg;
        self.inline_code_radius = radius;
        self
    }

    pub fn inline_widgets(
        mut self,
        segments: Vec<InlineSegment>,
        widgets: Vec<InlineWidget>,
    ) -> Self {
        self.segments = segments;
        self.widgets = widgets;
        self
    }

    pub fn selection(mut self, selection: Option<BlockSelection>) -> Self {
        self.selection = selection;
        self
    }

    pub fn on_link_click(mut self, cb: Option<LinkClickCallback>) -> Self {
        self.on_link_click = cb;
        self
    }

    pub fn wrap_text(mut self, wrap: bool) -> Self {
        self.wrap_text = wrap;
        self
    }
}

impl Styled for RichTextElement {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

pub struct RichTextLayoutState {
    font_size: Pixels,
    line_height: Pixels,
    is_mixed: bool,
    trailing_widget: Option<TrailingWidgetSpec>,
}

pub struct RichTextPrepaintState {
    hitbox: Hitbox,
    hovered_link: Option<usize>,
    is_mixed: bool,
}

impl Element for RichTextElement {
    type RequestLayoutState = RichTextLayoutState;
    type PrepaintState = RichTextPrepaintState;

    fn id(&self) -> Option<ElementId> {
        self.id.clone()
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.refine(&self.style);
        let text_style = window.text_style();
        let rem_size = window.rem_size();
        let font_size = style
            .text
            .font_size
            .map(|s| s.to_pixels(rem_size))
            .unwrap_or_else(|| text_style.font_size.to_pixels(rem_size));
        let line_height = style
            .text
            .line_height
            .map(|lh| lh.to_pixels(font_size.into(), rem_size))
            .unwrap_or_else(|| text_style.line_height_in_pixels(rem_size));

        let is_mixed = !self.widgets.is_empty();
        let mut trailing_widget: Option<TrailingWidgetSpec> = None;
        if is_mixed {
            // Measure every inline widget ONCE before Taffy's measure callback runs.
            let widget_sizes: Vec<Size<Pixels>> = self
                .widgets
                .iter_mut()
                .map(|w| {
                    w.element.layout_as_root(
                        size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                        window,
                        cx,
                    )
                })
                .collect();
            if self.segments.len() == 2
                && let InlineSegment::Text {
                    byte_start,
                    text,
                    runs,
                } = &self.segments[0]
                && let InlineSegment::Widget {
                    byte_range,
                    widget_ix,
                } = &self.segments[1]
            {
                let widget_size = widget_sizes.get(*widget_ix).copied().unwrap_or_default();
                trailing_widget = Some(TrailingWidgetSpec {
                    byte_start: *byte_start,
                    text: text.clone(),
                    runs: runs.clone(),
                    widget_byte_range: byte_range.clone(),
                    widget_ix: *widget_ix,
                    widget_size,
                });
            } else {
                prepare_mixed_atoms(
                    &mut self.cache.borrow_mut(),
                    &self.segments,
                    &widget_sizes,
                    font_size,
                    window,
                );
            }
        }

        let cache = Rc::clone(&self.cache);
        let text = self.text.clone();
        let runs = self.runs.clone();
        let wrap_text = self.wrap_text;
        let trailing_measure = trailing_widget.clone();

        let layout_id = window.request_measured_layout(
            style,
            move |known_dimensions, available_space, window, _cx| {
                let wrap_width = if !wrap_text {
                    None
                } else if let Some(w) = known_dimensions.width {
                    Some(w)
                } else {
                    match available_space.width {
                        AvailableSpace::Definite(w) => Some(w),
                        AvailableSpace::MinContent => Some(px(1.)), // px: min-content probe
                        AvailableSpace::MaxContent => None,
                    }
                };
                let key = LayoutKey {
                    wrap_width,
                    font_size,
                    line_height,
                };
                let mut cache = cache.borrow_mut();
                if let Some(spec) = &trailing_measure {
                    layout_trailing_widget(&mut cache, key, spec, window)
                } else if is_mixed {
                    layout_mixed_flow(&mut cache, key, window)
                } else {
                    layout_wrapped_text(&mut cache, key, &text, &runs, window)
                }
            },
        );

        (
            layout_id,
            RichTextLayoutState {
                font_size,
                line_height,
                is_mixed,
                trailing_widget,
            },
        )
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout_state: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        // Only reshape if final layout width is incompatible with the cached layout (shrink-to-fit
        // bubbles and repeated redraws hit the cached layout with zero reshaping).
        let final_wrap = self.wrap_text.then_some(bounds.size.width);
        let final_key = LayoutKey {
            wrap_width: final_wrap,
            font_size: layout_state.font_size,
            line_height: layout_state.line_height,
        };
        {
            let mut cache = self.cache.borrow_mut();
            let cache_ok = cache.matches_key(final_key, layout_state.is_mixed);
            if !cache_ok {
                if let Some(spec) = &layout_state.trailing_widget {
                    layout_trailing_widget(&mut cache, final_key, spec, window);
                } else if layout_state.is_mixed {
                    layout_mixed_flow(&mut cache, final_key, window);
                } else {
                    layout_wrapped_text(&mut cache, final_key, &self.text, &self.runs, window);
                }
            }
            cache.bounds = Some(bounds);
        }

        // Prepaint inline widgets at their computed row positions.
        if layout_state.is_mixed {
            let positions: Vec<(usize, Point<Pixels>)> = {
                let cache = self.cache.borrow();
                let mut list = Vec::new();
                if let CachedMode::Mixed(mixed) = &cache.mode {
                    for row in &mixed.rows {
                        for item in &row.items {
                            if let PlacedFlowItem::Widget {
                                widget_ix,
                                x,
                                y_offset,
                                ..
                            } = item
                            {
                                list.push((
                                    *widget_ix,
                                    point(
                                        bounds.origin.x + *x,
                                        bounds.origin.y + row.y + *y_offset,
                                    ),
                                ));
                            }
                        }
                    }
                }
                list
            };
            for (widget_ix, origin) in positions {
                if let Some(widget) = self.widgets.get_mut(widget_ix) {
                    widget.element.prepaint_at(origin, window, cx);
                }
            }
        }

        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let hovered_link = if hitbox.is_hovered(window) && !self.links.is_empty() {
            let pos = window.mouse_position();
            let cache = self.cache.borrow();
            cache
                .exact_index_for_position(pos)
                .and_then(|byte_ix| self.links.iter().position(|l| l.range.contains(&byte_ix)))
        } else {
            None
        };
        self.cache.borrow_mut().hovered_link = hovered_link;

        RichTextPrepaintState {
            hitbox,
            hovered_link,
            is_mixed: layout_state.is_mixed,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _layout_state: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if prepaint.hovered_link.is_some() {
            window.set_cursor_style(CursorStyle::PointingHand, &prepaint.hitbox);
        } else if self.selection.is_some() {
            window.set_cursor_style(CursorStyle::IBeam, &prepaint.hitbox);
        }

        let selection_range = self.selection.as_ref().and_then(|sel| {
            SelectionStore::block_selection(window, cx, &sel.view_id, sel.block_ix)
        });

        // 1. Paint inline code pills + selection highlights + text from the shared cache.
        {
            let cache = self.cache.borrow();

            if let Some(code_bg) = self.inline_code_bg {
                let pad_x = px(2.); // px: subtle inline-code pill horizontal bleed
                for range in &self.inline_code_ranges {
                    for rect in cache.selection_rects(range.clone()) {
                        let pill = Bounds::new(
                            point(rect.origin.x - pad_x, rect.origin.y + px(1.)), // px: inset
                            size(
                                rect.size.width + pad_x * 2.,
                                (rect.size.height - px(2.)).max(px(1.)), // px: vertical inset
                            ),
                        );
                        window.paint_quad(
                            fill(pill, code_bg).corner_radii(Corners::all(self.inline_code_radius)),
                        );
                    }
                }
            }

            if let (Some(sel_range), Some(sel)) = (selection_range, self.selection.as_ref()) {
                for rect in cache.selection_rects(sel_range) {
                    window.paint_quad(fill(rect, sel.selection_color));
                }
            }

            match &cache.mode {
                CachedMode::Empty => {}
                CachedMode::Wrapped(wrapped) => {
                    for (ix, line) in wrapped.lines.iter().enumerate() {
                        let origin =
                            point(bounds.origin.x, bounds.origin.y + wrapped.y_offsets[ix]);
                        let _ = line.paint_background(
                            origin,
                            wrapped.line_height,
                            TextAlign::Left,
                            Some(bounds),
                            window,
                            cx,
                        );
                        let _ = line.paint(
                            origin,
                            wrapped.line_height,
                            TextAlign::Left,
                            Some(bounds),
                            window,
                            cx,
                        );
                    }
                }
                CachedMode::Mixed(mixed) => {
                    for row in &mixed.rows {
                        for item in &row.items {
                            match item {
                                PlacedFlowItem::Text {
                                    x, y_offset, line, ..
                                } => {
                                    let origin = point(
                                        bounds.origin.x + *x,
                                        bounds.origin.y + row.y + *y_offset,
                                    );
                                    let _ = line.paint_background(
                                        origin,
                                        mixed.line_height,
                                        TextAlign::Left,
                                        None,
                                        window,
                                        cx,
                                    );
                                    let _ = line.paint(
                                        origin,
                                        mixed.line_height,
                                        TextAlign::Left,
                                        None,
                                        window,
                                        cx,
                                    );
                                }
                                PlacedFlowItem::WrappedText {
                                    x, y_offset, line, ..
                                } => {
                                    let origin = point(
                                        bounds.origin.x + *x,
                                        bounds.origin.y + row.y + *y_offset,
                                    );
                                    let _ = line.paint_background(
                                        origin,
                                        mixed.line_height,
                                        TextAlign::Left,
                                        Some(bounds),
                                        window,
                                        cx,
                                    );
                                    let _ = line.paint(
                                        origin,
                                        mixed.line_height,
                                        TextAlign::Left,
                                        Some(bounds),
                                        window,
                                        cx,
                                    );
                                }
                                PlacedFlowItem::Widget { .. } => {}
                            }
                        }
                    }
                }
            }

            // Hover underline over the hovered link span.
            if let Some(link_ix) = prepaint.hovered_link
                && let Some(link) = self.links.get(link_ix)
            {
                let underline = UnderlineStyle {
                    color: Some(self.link_color),
                    thickness: px(1.), // px: link hover underline hairline
                    wavy: false,
                };
                for rect in cache.selection_rects(link.range.clone()) {
                    window.paint_underline(
                        point(rect.origin.x, rect.bottom() - px(2.)), // px: baseline offset
                        rect.size.width,
                        &underline,
                    );
                }
            }
        }

        // 2. Paint inline custom widgets.
        if prepaint.is_mixed {
            for widget in &mut self.widgets {
                widget.element.paint(window, cx);
            }
        }

        // 3. Mouse hit-testing for selection & links using the shared layout cache.
        if self.selection.is_none() && self.links.is_empty() {
            return;
        }

        let cache_down = Rc::clone(&self.cache);
        let text_down = self.text.clone();
        let selection_down = self.selection.clone();
        let hitbox_down = prepaint.hitbox.clone();
        let down_pos = Rc::new(Cell::new(None::<Point<Pixels>>));
        let down_pos_down = Rc::clone(&down_pos);

        window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || !hitbox_down.is_hovered(window) {
                return;
            }
            if ev.button == MouseButton::Right {
                // Keep active selection intact so context menus can read `selected_text`.
                return;
            }
            cache_down.borrow_mut().last_mouse_down = Some(ev.clone());
            down_pos_down.set(Some(ev.position));

            let Some(sel) = &selection_down else {
                return;
            };
            if ev.button != MouseButton::Left {
                return;
            }
            if let Some(focus) = &sel.focus_handle {
                window.focus(focus, cx);
            }
            let Some(byte_ix) = cache_down
                .borrow()
                .index_for_position(ev.position, text_down.len())
            else {
                return;
            };
            let byte_ix = clamp_char_boundary(&text_down, byte_ix);
            match ev.click_count {
                2 => {
                    let word = word_range_at(&text_down, byte_ix);
                    SelectionStore::select_range(
                        window,
                        cx,
                        sel.view_id.clone(),
                        sel.format,
                        DocPoint {
                            block_ix: sel.block_ix,
                            byte_offset: word.start,
                        },
                        DocPoint {
                            block_ix: sel.block_ix,
                            byte_offset: word.end,
                        },
                        (*sel.all_blocks).clone(),
                    );
                }
                3.. => {
                    SelectionStore::select_range(
                        window,
                        cx,
                        sel.view_id.clone(),
                        sel.format,
                        DocPoint {
                            block_ix: sel.block_ix,
                            byte_offset: 0,
                        },
                        DocPoint {
                            block_ix: sel.block_ix,
                            byte_offset: text_down.len(),
                        },
                        (*sel.all_blocks).clone(),
                    );
                }
                _ => {
                    SelectionStore::start_drag(
                        window,
                        cx,
                        sel.view_id.clone(),
                        sel.format,
                        DocPoint {
                            block_ix: sel.block_ix,
                            byte_offset: byte_ix,
                        },
                        (*sel.all_blocks).clone(),
                        ev.modifiers.shift,
                    );
                }
            }
            window.refresh();
        });

        let cache_move = Rc::clone(&self.cache);
        let text_len_move = self.text.len();
        let selection_move = self.selection.clone();
        let links_move = self.links.clone();
        let hitbox_move = prepaint.hitbox.clone();
        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            if let Some(sel) = &selection_move
                && SelectionStore::is_dragging(window, cx, &sel.view_id)
            {
                if ev.pressed_button != Some(MouseButton::Left) {
                    if SelectionStore::end_drag(window, cx) {
                        window.refresh();
                    }
                    return;
                }
                let in_band = ev.position.y >= bounds.top() && ev.position.y <= bounds.bottom();
                let above_first = sel.block_ix == 0 && ev.position.y < bounds.top();
                let below_last =
                    sel.block_ix + 1 == sel.total_blocks && ev.position.y > bounds.bottom();
                if in_band || above_first || below_last {
                    let byte_offset = if above_first {
                        0
                    } else if below_last {
                        text_len_move
                    } else {
                        cache_move
                            .borrow()
                            .index_for_position(ev.position, text_len_move)
                            .unwrap_or(0)
                    };
                    if SelectionStore::update_drag(
                        window,
                        cx,
                        &sel.view_id,
                        DocPoint {
                            block_ix: sel.block_ix,
                            byte_offset,
                        },
                    ) {
                        window.refresh();
                    }
                }
                return;
            }

            if !links_move.is_empty() {
                let next_hover = if hitbox_move.is_hovered(window) {
                    cache_move
                        .borrow()
                        .exact_index_for_position(ev.position)
                        .and_then(|byte_ix| {
                            links_move.iter().position(|l| l.range.contains(&byte_ix))
                        })
                } else {
                    None
                };
                let mut cache = cache_move.borrow_mut();
                if cache.hovered_link != next_hover {
                    cache.hovered_link = next_hover;
                    window.refresh();
                }
            }
        });

        let cache_up = Rc::clone(&self.cache);
        let links_up = self.links.clone();
        let on_link_click = self.on_link_click.clone();
        let selection_up = self.selection.clone();
        let down_pos_up = down_pos;
        window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            let was_dragging = selection_up
                .as_ref()
                .is_some_and(|sel| SelectionStore::is_dragging(window, cx, &sel.view_id));
            if was_dragging {
                SelectionStore::end_drag(window, cx);
                window.refresh();
            }

            let Some(down) = cache_up.borrow_mut().last_mouse_down.take() else {
                return;
            };
            let start_pt = down_pos_up.take().unwrap_or(down.position);
            let drag_dist = (f32::from(ev.position.x - start_pt.x))
                .hypot(f32::from(ev.position.y - start_pt.y));
            if drag_dist > 4.0 || ev.button == MouseButton::Right {
                return;
            }
            if let Some(on_link) = &on_link_click
                && let Some(byte_ix) = cache_up.borrow().exact_index_for_position(ev.position)
                && let Some(link) = links_up.iter().find(|l| l.range.contains(&byte_ix))
            {
                let click = ClickEvent::Mouse(MouseClickEvent {
                    down,
                    up: ev.clone(),
                });
                on_link(&link.url, &click, window, cx);
            }
        });
    }
}

const WRAP_EPSILON: Pixels = px(0.5); // px: sub-pixel wrap-width cache tolerance

fn layout_key_matches(
    cached_key: LayoutKey,
    cached_size: Size<Pixels>,
    had_wrap: bool,
    req: LayoutKey,
) -> bool {
    if cached_key.font_size != req.font_size || cached_key.line_height != req.line_height {
        return false;
    }
    match (cached_key.wrap_width, req.wrap_width) {
        (None, None) => true,
        (Some(a), Some(b)) if f32::from(a - b).abs() <= 0.5 => true,
        (None, Some(req_w)) => cached_size.width <= req_w + WRAP_EPSILON,
        (Some(_), None) => !had_wrap,
        (Some(prev_w), Some(req_w)) => {
            if !had_wrap {
                req_w >= cached_size.width - WRAP_EPSILON
            } else {
                req_w >= cached_size.width - WRAP_EPSILON && req_w <= prev_w + WRAP_EPSILON
            }
        }
    }
}

impl RichTextLayoutCache {
    fn matches_key(&self, req: LayoutKey, is_mixed: bool) -> bool {
        let Some(prev) = self.key else {
            return false;
        };
        match (&self.mode, is_mixed) {
            (CachedMode::Wrapped(w), false) => layout_key_matches(prev, w.size, w.had_wrap, req),
            (CachedMode::Mixed(m), true) => layout_key_matches(prev, m.size, m.had_wrap, req),
            _ => false,
        }
    }
}

fn layout_wrapped_text(
    cache: &mut RichTextLayoutCache,
    key: LayoutKey,
    text: &SharedString,
    runs: &[TextRun],
    window: &mut Window,
) -> Size<Pixels> {
    if cache.matches_key(key, false)
        && let CachedMode::Wrapped(wrapped) = &cache.mode
    {
        return wrapped.size;
    }
    // Taffy probes `MaxContent` (`wrap_width: None`) before definite layout on every frame.
    // Serve repeated unwrapped probes from `unwrapped_size` without evicting the wrapped layout.
    if key.wrap_width.is_none()
        && let Some((fs, lh, sz)) = cache.unwrapped_size
        && fs == key.font_size
        && lh == key.line_height
        && matches!(cache.mode, CachedMode::Wrapped(_))
    {
        return sz;
    }

    if text.is_empty() {
        let empty_size = size(Pixels::ZERO, key.line_height);
        cache.key = Some(key);
        cache.unwrapped_size = Some((key.font_size, key.line_height, empty_size));
        cache.mode = CachedMode::Wrapped(WrappedTextLayout {
            lines: Vec::new(),
            byte_starts: Vec::new(),
            y_offsets: Vec::new(),
            line_height: key.line_height,
            size: empty_size,
            had_wrap: false,
        });
        return empty_size;
    }

    cache.shape_count += 1;
    let shaped: Vec<WrappedLine> = window
        .text_system()
        .shape_text(text.clone(), key.font_size, runs, key.wrap_width, None)
        .map(|lines| lines.into_iter().collect())
        .unwrap_or_default();

    let mut byte_starts = Vec::with_capacity(shaped.len());
    let mut y_offsets = Vec::with_capacity(shaped.len());
    let mut byte_cursor = 0usize;
    let mut y = Pixels::ZERO;
    let mut max_w = Pixels::ZERO;
    let mut had_wrap = false;
    for (ix, line) in shaped.iter().enumerate() {
        if !line.wrap_boundaries.is_empty() {
            had_wrap = true;
        }
        byte_starts.push(byte_cursor);
        y_offsets.push(y);
        let line_size = line.size(key.line_height);
        max_w = max_w.max(line_size.width);
        y += line_size.height;
        byte_cursor += line.len();
        if ix + 1 < shaped.len() && text.as_bytes().get(byte_cursor) == Some(&b'\n') {
            byte_cursor += 1;
        }
    }
    let total = size(max_w.ceil(), y.max(key.line_height).ceil());
    if key.wrap_width.is_none() || !had_wrap {
        cache.unwrapped_size = Some((key.font_size, key.line_height, total));
    }
    if key.wrap_width.is_none() && matches!(cache.mode, CachedMode::Wrapped(_)) {
        return total;
    }
    cache.key = Some(key);
    cache.mode = CachedMode::Wrapped(WrappedTextLayout {
        lines: shaped,
        byte_starts,
        y_offsets,
        line_height: key.line_height,
        size: total,
        had_wrap,
    });
    total
}

fn layout_trailing_widget(
    cache: &mut RichTextLayoutCache,
    key: LayoutKey,
    spec: &TrailingWidgetSpec,
    window: &mut Window,
) -> Size<Pixels> {
    if cache.widget_sizes.as_slice() != [spec.widget_size] {
        cache.key = None;
        cache.unwrapped_size = None;
        cache.widget_sizes.clear();
        cache.widget_sizes.push(spec.widget_size);
    }
    if cache.matches_key(key, true)
        && let CachedMode::Mixed(mixed) = &cache.mode
    {
        return mixed.size;
    }
    if key.wrap_width.is_none()
        && let Some((fs, lh, sz)) = cache.unwrapped_size
        && fs == key.font_size
        && lh == key.line_height
        && matches!(cache.mode, CachedMode::Mixed(_))
    {
        return sz;
    }

    let max_w = key.wrap_width.unwrap_or(Pixels::MAX);
    let line_h = key.line_height;
    let w_size = spec.widget_size;

    let shaped: Vec<WrappedLine> = if spec.text.is_empty() {
        Vec::new()
    } else {
        cache.shape_count += 1;
        window
            .text_system()
            .shape_text(
                spec.text.clone(),
                key.font_size,
                &spec.runs,
                key.wrap_width,
                None,
            )
            .map(|lines| lines.into_iter().collect())
            .unwrap_or_default()
    };

    let mut rows: Vec<PlacedFlowRow> = Vec::with_capacity(shaped.len() + 1);
    let mut byte_cursor = spec.byte_start;
    let mut y = Pixels::ZERO;
    let mut widest = Pixels::ZERO;
    let mut had_wrap = false;

    for (ix, line) in shaped.into_iter().enumerate() {
        if !line.wrap_boundaries.is_empty() {
            had_wrap = true;
        }
        let line_len = line.len();
        let line_size = line.size(line_h);
        widest = widest.max(line_size.width);
        let row_h = line_size.height.max(line_h);
        rows.push(PlacedFlowRow {
            y,
            height: row_h,
            items: vec![PlacedFlowItem::WrappedText {
                byte_start: byte_cursor,
                byte_end: byte_cursor + line_len,
                x: Pixels::ZERO,
                y_offset: Pixels::ZERO,
                line,
            }],
        });
        y += row_h;
        byte_cursor += line_len;
        let rel_cursor = byte_cursor - spec.byte_start;
        if ix + 1 < rows.capacity() && spec.text.as_bytes().get(rel_cursor) == Some(&b'\n') {
            byte_cursor += 1;
        }
    }

    // Place the trailing widget inline on the last visual sub-line if it fits, else wrap it onto
    // a new row below.
    let mut placed_inline = false;
    if let Some(last_row) = rows.last_mut()
        && let Some(PlacedFlowItem::WrappedText { line, .. }) = last_row.items.first()
    {
        let (last_sub_w, last_sub_y) = if let Some(b) = line.wrap_boundaries.last() {
            let start_b = line.unwrapped_layout.runs[b.run_ix].glyphs[b.glyph_ix].index;
            let w = line.unwrapped_layout.width - line.unwrapped_layout.x_for_index(start_b);
            (
                w.max(Pixels::ZERO),
                line_h * line.wrap_boundaries.len() as f32,
            )
        } else {
            (line.unwrapped_layout.width, Pixels::ZERO)
        };
        if last_sub_w + w_size.width <= max_w {
            let widget_y = last_sub_y + ((line_h - w_size.height) / 2.).max(Pixels::ZERO);
            let needed_h = last_sub_y + w_size.height.max(line_h);
            if needed_h > last_row.height {
                y += needed_h - last_row.height;
                last_row.height = needed_h;
            }
            widest = widest.max(last_sub_w + w_size.width);
            last_row.items.push(PlacedFlowItem::Widget {
                byte_range: spec.widget_byte_range.clone(),
                widget_ix: spec.widget_ix,
                x: last_sub_w,
                y_offset: widget_y,
                size: w_size,
            });
            placed_inline = true;
        } else {
            had_wrap = true;
        }
    }

    if !placed_inline {
        let row_h = w_size.height.max(line_h);
        let widget_y = ((row_h - w_size.height) / 2.).max(Pixels::ZERO);
        widest = widest.max(w_size.width);
        rows.push(PlacedFlowRow {
            y,
            height: row_h,
            items: vec![PlacedFlowItem::Widget {
                byte_range: spec.widget_byte_range.clone(),
                widget_ix: spec.widget_ix,
                x: Pixels::ZERO,
                y_offset: widget_y,
                size: w_size,
            }],
        });
        y += row_h;
    }

    let total = size(widest.ceil(), y.max(line_h).ceil());
    if key.wrap_width.is_none() || !had_wrap {
        cache.unwrapped_size = Some((key.font_size, key.line_height, total));
    }
    if key.wrap_width.is_none() && matches!(cache.mode, CachedMode::Mixed(_)) {
        return total;
    }
    cache.key = Some(key);
    cache.mode = CachedMode::Mixed(MixedFlowLayout {
        rows,
        line_height: line_h,
        size: total,
        had_wrap,
    });
    total
}

fn prepare_mixed_atoms(
    cache: &mut RichTextLayoutCache,
    segments: &[InlineSegment],
    widget_sizes: &[Size<Pixels>],
    font_size: Pixels,
    window: &mut Window,
) {
    // Atoms are shaped once per frame/font-size so Taffy re-measures do pure arithmetic.
    if cache.atoms_font_size == Some(font_size) && !cache.atoms.is_empty() {
        if cache.widget_sizes == widget_sizes {
            return;
        }
        // Widget dimensions changed (e.g. emote transitioned Loading -> Failed text): update
        // widget atom sizes in place without re-shaping text, and invalidate cached row wrapping.
        for atom in &mut cache.atoms {
            if let FlowAtom::Widget {
                widget_ix, size, ..
            } = atom
            {
                *size = widget_sizes.get(*widget_ix).copied().unwrap_or_default();
            }
        }
        cache.widget_sizes.clear();
        cache.widget_sizes.extend_from_slice(widget_sizes);
        cache.key = None;
        cache.unwrapped_size = None;
        return;
    }
    cache.atoms.clear();
    cache.atoms_font_size = Some(font_size);
    cache.widget_sizes.clear();
    cache.widget_sizes.extend_from_slice(widget_sizes);
    cache.key = None;
    cache.unwrapped_size = None;
    cache.shape_count += 1;

    for seg in segments {
        match seg {
            InlineSegment::Widget {
                byte_range,
                widget_ix,
            } => {
                let sz = widget_sizes.get(*widget_ix).copied().unwrap_or_default();
                cache.atoms.push(FlowAtom::Widget {
                    byte_range: byte_range.clone(),
                    widget_ix: *widget_ix,
                    size: sz,
                });
            }
            InlineSegment::Text {
                byte_start,
                text,
                runs,
            } => {
                split_text_into_atoms(*byte_start, text, runs, font_size, window, &mut cache.atoms);
            }
        }
    }
}

fn split_text_into_atoms(
    base_byte: usize,
    text: &str,
    runs: &[TextRun],
    font_size: Pixels,
    window: &Window,
    out: &mut Vec<FlowAtom>,
) {
    let mut i = 0usize;
    let len = text.len();
    while i < len {
        let ch = text[i..].chars().next().expect("valid index");
        if ch == '\n' {
            out.push(FlowAtom::Newline);
            i += 1;
            continue;
        }
        let token_start = i;
        if ch.is_whitespace() {
            while i < len {
                let c = text[i..].chars().next().expect("valid index");
                if c == '\n' || !c.is_whitespace() {
                    break;
                }
                i += c.len_utf8();
            }
        } else {
            while i < len {
                let c = text[i..].chars().next().expect("valid index");
                if c.is_whitespace() {
                    break;
                }
                i += c.len_utf8();
            }
        }
        let slice_range = token_start..i;
        let sub_text = SharedString::from(text[slice_range.clone()].to_owned());
        let sub_runs = slice_runs(runs, slice_range);
        let shaped = window
            .text_system()
            .shape_line(sub_text.clone(), font_size, &sub_runs, None);
        out.push(FlowAtom::Text {
            byte_start: base_byte + token_start,
            text: sub_text,
            runs: sub_runs,
            shaped: Rc::new(shaped),
        });
    }
}

fn slice_runs(runs: &[TextRun], range: Range<usize>) -> Vec<TextRun> {
    let mut out = Vec::new();
    let mut cursor = 0usize;
    for run in runs {
        let run_end = cursor + run.len;
        let overlap_start = range.start.max(cursor);
        let overlap_end = range.end.min(run_end);
        if overlap_start < overlap_end {
            let mut sub = run.clone();
            sub.len = overlap_end - overlap_start;
            out.push(sub);
        }
        cursor = run_end;
        if cursor >= range.end {
            break;
        }
    }
    out
}

fn layout_mixed_flow(
    cache: &mut RichTextLayoutCache,
    key: LayoutKey,
    window: &mut Window,
) -> Size<Pixels> {
    if cache.matches_key(key, true)
        && let CachedMode::Mixed(mixed) = &cache.mode
    {
        return mixed.size;
    }
    if key.wrap_width.is_none()
        && let Some((fs, lh, sz)) = cache.unwrapped_size
        && fs == key.font_size
        && lh == key.line_height
        && matches!(cache.mode, CachedMode::Mixed(_))
    {
        return sz;
    }

    let max_w = key.wrap_width.unwrap_or(Pixels::MAX);
    let line_h = key.line_height;
    let mut rows: Vec<PlacedFlowRow> = Vec::new();
    let mut cur_items: Vec<PlacedFlowItem> = Vec::new();
    let mut cur_x = Pixels::ZERO;
    let mut cur_y = Pixels::ZERO;
    let mut cur_h = line_h;
    let mut widest = Pixels::ZERO;
    let mut had_wrap = false;

    let flush_row = |rows: &mut Vec<PlacedFlowRow>,
                     items: &mut Vec<PlacedFlowItem>,
                     x: &mut Pixels,
                     y: &mut Pixels,
                     h: &mut Pixels,
                     widest: &mut Pixels| {
        // Vertically center items inside tall rows (e.g. a jumbo 7TV emote next to text).
        let row_h = *h;
        for item in items.iter_mut() {
            match item {
                PlacedFlowItem::Text { y_offset, .. } => {
                    *y_offset = ((row_h - line_h) / 2.).max(Pixels::ZERO);
                }
                PlacedFlowItem::Widget {
                    y_offset,
                    size: w_size,
                    ..
                } => {
                    *y_offset = ((row_h - w_size.height) / 2.).max(Pixels::ZERO);
                }
                PlacedFlowItem::WrappedText { y_offset, .. } => {
                    *y_offset = Pixels::ZERO;
                }
            }
        }
        *widest = (*widest).max(*x);
        rows.push(PlacedFlowRow {
            y: *y,
            height: row_h,
            items: std::mem::take(items),
        });
        *y += row_h;
        *x = Pixels::ZERO;
        *h = line_h;
    };

    for atom in &cache.atoms {
        match atom {
            FlowAtom::Newline => {
                flush_row(
                    &mut rows,
                    &mut cur_items,
                    &mut cur_x,
                    &mut cur_y,
                    &mut cur_h,
                    &mut widest,
                );
            }
            FlowAtom::Text {
                byte_start,
                text,
                runs,
                shaped,
            } => {
                let w = shaped.width();
                let is_space = text.chars().all(char::is_whitespace);
                if cur_x > Pixels::ZERO && cur_x + w > max_w {
                    had_wrap = true;
                    flush_row(
                        &mut rows,
                        &mut cur_items,
                        &mut cur_x,
                        &mut cur_y,
                        &mut cur_h,
                        &mut widest,
                    );
                    if is_space {
                        continue;
                    }
                }
                if cur_x == Pixels::ZERO && w > max_w && key.wrap_width.is_some() {
                    had_wrap = true;
                    // Single unbreakable word wider than the container: wrap it cleanly.
                    if let Ok(wrapped_lines) = window.text_system().shape_text(
                        text.clone(),
                        key.font_size,
                        runs,
                        key.wrap_width,
                        None,
                    ) && let Some(wrapped) = wrapped_lines.into_iter().next()
                    {
                        let sz = wrapped.size(line_h);
                        cur_h = cur_h.max(sz.height);
                        cur_x = sz.width;
                        cur_items.push(PlacedFlowItem::WrappedText {
                            byte_start: *byte_start,
                            byte_end: byte_start + text.len(),
                            x: Pixels::ZERO,
                            y_offset: Pixels::ZERO,
                            line: wrapped,
                        });
                        flush_row(
                            &mut rows,
                            &mut cur_items,
                            &mut cur_x,
                            &mut cur_y,
                            &mut cur_h,
                            &mut widest,
                        );
                        continue;
                    }
                }
                cur_items.push(PlacedFlowItem::Text {
                    byte_start: *byte_start,
                    byte_end: byte_start + text.len(),
                    x: cur_x,
                    y_offset: Pixels::ZERO,
                    width: w,
                    line: Rc::clone(shaped),
                });
                cur_x += w;
            }
            FlowAtom::Widget {
                byte_range,
                widget_ix,
                size: w_size,
            } => {
                if cur_x > Pixels::ZERO && cur_x + w_size.width > max_w {
                    had_wrap = true;
                    flush_row(
                        &mut rows,
                        &mut cur_items,
                        &mut cur_x,
                        &mut cur_y,
                        &mut cur_h,
                        &mut widest,
                    );
                }
                cur_items.push(PlacedFlowItem::Widget {
                    byte_range: byte_range.clone(),
                    widget_ix: *widget_ix,
                    x: cur_x,
                    y_offset: Pixels::ZERO,
                    size: *w_size,
                });
                cur_x += w_size.width;
                cur_h = cur_h.max(w_size.height);
            }
        }
    }

    if !cur_items.is_empty() || rows.is_empty() {
        flush_row(
            &mut rows,
            &mut cur_items,
            &mut cur_x,
            &mut cur_y,
            &mut cur_h,
            &mut widest,
        );
    }

    let total = size(widest.ceil(), cur_y.max(line_h).ceil());
    if key.wrap_width.is_none() || !had_wrap {
        cache.unwrapped_size = Some((key.font_size, key.line_height, total));
    }
    if key.wrap_width.is_none() && matches!(cache.mode, CachedMode::Mixed(_)) {
        return total;
    }
    cache.key = Some(key);
    cache.mode = CachedMode::Mixed(MixedFlowLayout {
        rows,
        line_height: line_h,
        size: total,
        had_wrap,
    });
    total
}
