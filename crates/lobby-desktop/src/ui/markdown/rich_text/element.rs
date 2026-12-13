//! Element layout, prepaint, paint, link hit-testing, and drag selection for RichTextElement.

use std::{
    cell::{Cell, RefCell},
    ops::Range,
    panic::Location,
    rc::Rc,
};

use gpui::{
    App, AvailableSpace, Bounds, ClickEvent, Corners, CursorStyle, DispatchPhase, Element,
    ElementId, GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, LayoutId,
    MouseButton, MouseClickEvent, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    Refineable as _, SharedString, Size, Style, StyleRefinement, Styled, TextAlign, TextRun,
    UnderlineStyle, Window, fill, point, px, size,
};

use super::{
    BlockSelection, CachedMode, InlineSegment, InlineWidget, LayoutKey, LinkClickCallback,
    LinkSpan, PlacedFlowItem, RichTextLayoutCache, TrailingWidgetSpec,
    layout::{layout_mixed_flow, layout_trailing_widget, layout_wrapped_text, prepare_mixed_atoms},
};
use crate::ui::markdown::selection::{
    DocPoint, SelectionStore, clamp_char_boundary, word_range_at,
};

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
