//! Shared text + inline-token layout and hit-testing geometry for single-line and multi-line
//! text inputs.
//!
//! Both `prepaint`/`paint` and mouse/IME queries (`range_to_bounds`, `bounds_for_range`,
//! `selection_bounds_for_range`, `character_index_for_point`, `Up`/`Down`) read the same
//! [`TextLayout`] produced from one shaping pass.

use std::ops::Range;

use gpui::{
    Bounds, Font, Hsla, Pixels, Point, ShapedLine, SharedString, Size, TextRun, UnderlineStyle,
    Window, point, px, size,
};

use super::{
    text::{
        build_masked, masked_to_orig_offset, next_grapheme, orig_to_masked_offset, prev_grapheme,
    },
    tokens::{InlineTokenSpan, snap_nearest},
};

/// Caret thickness in pixels (hairline width that stays crisp at every UI scale).
pub(crate) const CARET_WIDTH_PX: f32 = 2.;

/// One visual item placed along a [`VisualRow`].
#[derive(Clone)]
pub(crate) enum RowItem {
    Text {
        byte_range: Range<usize>,
        x: Pixels,
        width: Pixels,
        line: Box<ShapedLine>,
        /// Maps each grapheme start in `byte_range` (relative to `byte_range.start`) when masked.
        masked_map: Option<Vec<usize>>,
    },
    Token {
        token_index: usize,
        byte_range: Range<usize>,
        x: Pixels,
        width: Pixels,
        height: Pixels,
    },
}

impl RowItem {
    pub(crate) fn byte_range(&self) -> Range<usize> {
        match self {
            Self::Text { byte_range, .. } | Self::Token { byte_range, .. } => byte_range.clone(),
        }
    }

    pub(crate) fn x(&self) -> Pixels {
        match self {
            Self::Text { x, .. } | Self::Token { x, .. } => *x,
        }
    }

    pub(crate) fn width(&self) -> Pixels {
        match self {
            Self::Text { width, .. } | Self::Token { width, .. } => *width,
        }
    }
}

/// One laid-out visual line (either a whole single-line input or one wrapped visual row).
#[derive(Clone)]
pub(crate) struct VisualRow {
    pub(crate) y: Pixels,
    pub(crate) height: Pixels,
    pub(crate) width: Pixels,
    pub(crate) byte_range: Range<usize>,
    /// True when this visual row ends at a hard `'\n'` (or end of text) rather than a soft wrap.
    pub(crate) ends_paragraph: bool,
    pub(crate) items: Vec<RowItem>,
}

/// Complete shaped layout for one frame of a text input, shared by paint and hit-testing.
#[derive(Clone)]
pub(crate) struct TextLayout {
    pub(crate) text_len: usize,
    pub(crate) line_height: Pixels,
    pub(crate) content_size: Size<Pixels>,
    /// Window-space origin of the inner content box (bounds.origin + paddings.top_left).
    pub(crate) content_origin: Point<Pixels>,
    /// Inner viewport size (bounds.size - paddings).
    pub(crate) viewport_size: Size<Pixels>,
    /// Scroll offset (non-negative pixels scrolled down/right into content).
    pub(crate) scroll_offset: Point<Pixels>,
    pub(crate) rows: Vec<VisualRow>,
}

/// Input parameters for [`build_layout`].
pub(crate) struct LayoutParams<'a> {
    pub(crate) text: &'a str,
    pub(crate) tokens: &'a [InlineTokenSpan],
    pub(crate) token_sizes: &'a [Size<Pixels>],
    pub(crate) marked_range: Option<Range<usize>>,
    pub(crate) masked: bool,
    pub(crate) font: Font,
    pub(crate) font_size: Pixels,
    pub(crate) line_height: Pixels,
    pub(crate) text_color: Hsla,
    pub(crate) wrap_width: Option<Pixels>,
}

#[derive(Clone)]
enum ParagraphSegment {
    Text(Range<usize>),
    Token {
        token_index: usize,
        range: Range<usize>,
    },
}

/// Shapes `params.text` and its inline tokens into visual rows.
pub(crate) fn build_layout(params: &LayoutParams<'_>, window: &Window) -> TextLayout {
    let mut rows = Vec::new();
    let mut y = px(0.); // px: layout accumulation origin
    let mut max_width = px(0.); // px: layout accumulation width

    let text = params.text;
    let mut para_start = 0usize;

    loop {
        let next_nl = text[para_start..].find('\n').map(|rel| para_start + rel);
        let para_end = next_nl.unwrap_or(text.len());
        let segments = partition_paragraph(para_start..para_end, params.tokens);

        let start_row_count = rows.len();
        layout_paragraph(
            &segments,
            para_start,
            para_end,
            params,
            window,
            &mut rows,
            &mut y,
            &mut max_width,
        );
        if rows.len() == start_row_count {
            rows.push(VisualRow {
                y,
                height: params.line_height,
                width: px(0.), // px: empty line width
                byte_range: para_start..para_end,
                ends_paragraph: true,
                items: Vec::new(),
            });
            y += params.line_height;
        } else if let Some(last) = rows.last_mut() {
            last.ends_paragraph = true;
            last.byte_range.end = para_end;
        }

        match next_nl {
            Some(nl) => para_start = nl + 1,
            None => break,
        }
    }

    TextLayout {
        text_len: text.len(),
        line_height: params.line_height,
        content_size: size(max_width, y.max(params.line_height)),
        content_origin: Point::default(),
        viewport_size: Size::default(),
        scroll_offset: Point::default(),
        rows,
    }
}

fn partition_paragraph(para: Range<usize>, tokens: &[InlineTokenSpan]) -> Vec<ParagraphSegment> {
    let mut out = Vec::new();
    let mut cursor = para.start;
    let first = tokens.partition_point(|t| t.range.end <= para.start);
    for (idx, span) in tokens.iter().enumerate().skip(first) {
        if span.range.start >= para.end {
            break;
        }
        if span.range.start > cursor {
            out.push(ParagraphSegment::Text(cursor..span.range.start));
        }
        out.push(ParagraphSegment::Token {
            token_index: idx,
            range: span.range.clone(),
        });
        cursor = span.range.end;
    }
    if cursor < para.end {
        out.push(ParagraphSegment::Text(cursor..para.end));
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn layout_paragraph(
    segments: &[ParagraphSegment],
    para_start: usize,
    para_end: usize,
    params: &LayoutParams<'_>,
    window: &Window,
    rows: &mut Vec<VisualRow>,
    y: &mut Pixels,
    max_width: &mut Pixels,
) {
    if segments.is_empty() {
        return;
    }

    let mut cur_items: Vec<RowItem> = Vec::new();
    let mut cur_start = para_start;
    let mut cur_end = para_start;
    let mut pen_x = px(0.); // px: row cursor x
    let mut row_h = params.line_height;

    let flush_row = |rows: &mut Vec<VisualRow>,
                     cur_items: &mut Vec<RowItem>,
                     cur_start: &mut usize,
                     cur_end: usize,
                     pen_x: &mut Pixels,
                     row_h: &mut Pixels,
                     y: &mut Pixels,
                     max_width: &mut Pixels| {
        let items = std::mem::take(cur_items);
        let w = *pen_x;
        let h = *row_h;
        rows.push(VisualRow {
            y: *y,
            height: h,
            width: w,
            byte_range: *cur_start..cur_end,
            ends_paragraph: false,
            items,
        });
        *y += h;
        *max_width = (*max_width).max(w);
        *cur_start = cur_end;
        *pen_x = px(0.); // px: reset row cursor x
        *row_h = params.line_height;
    };

    for seg in segments {
        match seg {
            ParagraphSegment::Token { token_index, range } => {
                let sz = params
                    .token_sizes
                    .get(*token_index)
                    .copied()
                    .unwrap_or_else(|| size(params.line_height, params.line_height));
                if let Some(wrap_w) = params.wrap_width
                    && !cur_items.is_empty()
                    && pen_x + sz.width > wrap_w
                {
                    flush_row(
                        rows,
                        &mut cur_items,
                        &mut cur_start,
                        cur_end,
                        &mut pen_x,
                        &mut row_h,
                        y,
                        max_width,
                    );
                }
                cur_items.push(RowItem::Token {
                    token_index: *token_index,
                    byte_range: range.clone(),
                    x: pen_x,
                    width: sz.width,
                    height: sz.height,
                });
                pen_x += sz.width;
                row_h = row_h.max(sz.height);
                cur_end = range.end;
            }
            ParagraphSegment::Text(range) => {
                let raw_slice = &params.text[range.clone()];
                let (display_str, masked_map) = if params.masked {
                    let (m, map) = build_masked(raw_slice);
                    (m, Some(map))
                } else {
                    (raw_slice.to_owned(), None)
                };

                let runs = build_text_runs(
                    &display_str,
                    range.clone(),
                    masked_map.as_deref(),
                    params.marked_range.clone(),
                    &params.font,
                    params.text_color,
                );
                let mut shaped = window.text_system().shape_line(
                    SharedString::from(display_str),
                    params.font_size,
                    &runs,
                    None,
                );

                let Some(wrap_w) = params.wrap_width else {
                    let w = shaped.width();
                    cur_items.push(RowItem::Text {
                        byte_range: range.clone(),
                        x: pen_x,
                        width: w,
                        line: Box::new(shaped),
                        masked_map,
                    });
                    pen_x += w;
                    cur_end = range.end;
                    continue;
                };

                let mut seg_orig_cursor = range.start;
                let mut seg_masked_cursor = 0usize;
                while !shaped.text.is_empty() {
                    let avail = wrap_w - pen_x;
                    if shaped.width() <= avail || wrap_w <= Pixels::ZERO {
                        let w = shaped.width();
                        let sub_map = masked_map.as_ref().map(|map| {
                            slice_masked_map(map, seg_orig_cursor - range.start, raw_slice.len())
                        });
                        cur_items.push(RowItem::Text {
                            byte_range: seg_orig_cursor..range.end,
                            x: pen_x,
                            width: w,
                            line: Box::new(shaped),
                            masked_map: sub_map,
                        });
                        pen_x += w;
                        cur_end = range.end;
                        break;
                    }

                    if avail <= Pixels::ZERO && !cur_items.is_empty() {
                        flush_row(
                            rows,
                            &mut cur_items,
                            &mut cur_start,
                            cur_end,
                            &mut pen_x,
                            &mut row_h,
                            y,
                            max_width,
                        );
                        continue;
                    }

                    let split = choose_wrap_split(&shaped, avail, !cur_items.is_empty());
                    if split == 0 {
                        flush_row(
                            rows,
                            &mut cur_items,
                            &mut cur_start,
                            cur_end,
                            &mut pen_x,
                            &mut row_h,
                            y,
                            max_width,
                        );
                        continue;
                    }

                    if split >= shaped.len() {
                        let w = shaped.width();
                        let sub_map = masked_map.as_ref().map(|map| {
                            slice_masked_map(map, seg_orig_cursor - range.start, raw_slice.len())
                        });
                        cur_items.push(RowItem::Text {
                            byte_range: seg_orig_cursor..range.end,
                            x: pen_x,
                            width: w,
                            line: Box::new(shaped),
                            masked_map: sub_map,
                        });
                        pen_x += w;
                        cur_end = range.end;
                        break;
                    }

                    let (head, tail) = shaped.split_at(split);
                    let next_masked_cursor = seg_masked_cursor + split;
                    let next_orig_end = match masked_map.as_deref() {
                        Some(map) => range.start + masked_to_orig_offset(map, next_masked_cursor),
                        None => seg_orig_cursor + split,
                    };
                    let sub_map = masked_map.as_ref().map(|map| {
                        slice_masked_map(
                            map,
                            seg_orig_cursor - range.start,
                            next_orig_end - range.start,
                        )
                    });
                    let w = head.width();
                    cur_items.push(RowItem::Text {
                        byte_range: seg_orig_cursor..next_orig_end,
                        x: pen_x,
                        width: w,
                        line: Box::new(head),
                        masked_map: sub_map,
                    });
                    pen_x += w;
                    cur_end = next_orig_end;
                    flush_row(
                        rows,
                        &mut cur_items,
                        &mut cur_start,
                        cur_end,
                        &mut pen_x,
                        &mut row_h,
                        y,
                        max_width,
                    );
                    seg_orig_cursor = next_orig_end;
                    seg_masked_cursor = next_masked_cursor;
                    shaped = tail;
                }
            }
        }
    }

    if !cur_items.is_empty() || cur_end < para_end {
        flush_row(
            rows,
            &mut cur_items,
            &mut cur_start,
            para_end,
            &mut pen_x,
            &mut row_h,
            y,
            max_width,
        );
    }
}

/// Picks a UTF-8 byte index in `shaped` that fits within `avail`. Returns `0` when the caller
/// should wrap to a fresh row before placing the current word.
fn choose_wrap_split(shaped: &ShapedLine, avail: Pixels, has_prefix_on_row: bool) -> usize {
    let text = shaped.text.as_ref();
    let mut idx = shaped.closest_index_for_x(avail).min(text.len());
    while idx > 0 && shaped.x_for_index(idx) > avail {
        idx = prev_grapheme(text, idx);
    }
    if idx == 0 {
        return if has_prefix_on_row {
            0
        } else {
            next_grapheme(text, 0)
        };
    }
    if idx >= text.len() {
        return text.len();
    }
    // Prefer breaking right after the last whitespace that fits.
    if let Some((ws_pos, ch)) = text[..idx]
        .char_indices()
        .rev()
        .find(|(_, c)| c.is_whitespace())
    {
        let after = ws_pos + ch.len_utf8();
        if after > 0 {
            return after;
        }
    }
    // No whitespace before `idx`: if this row already has content, push the whole word to next row.
    if has_prefix_on_row { 0 } else { idx }
}

fn slice_masked_map(map: &[usize], rel_start: usize, rel_end: usize) -> Vec<usize> {
    let mut sub = Vec::new();
    for &orig in map {
        if orig >= rel_start && orig <= rel_end {
            sub.push(orig - rel_start);
        }
    }
    if sub.last().copied() != Some(rel_end - rel_start) {
        sub.push(rel_end - rel_start);
    }
    sub
}

fn build_text_runs(
    display_text: &str,
    orig_range: Range<usize>,
    masked_map: Option<&[usize]>,
    marked_range: Option<Range<usize>>,
    font: &Font,
    color: Hsla,
) -> Vec<TextRun> {
    let len = display_text.len();
    if len == 0 {
        return Vec::new();
    }
    let plain = |run_len: usize| TextRun {
        len: run_len,
        font: font.clone(),
        color,
        background_color: None,
        underline: None,
        strikethrough: None,
    };

    let Some(marked) = marked_range else {
        return vec![plain(len)];
    };
    let overlap_start = marked.start.max(orig_range.start);
    let overlap_end = marked.end.min(orig_range.end);
    if overlap_start >= overlap_end {
        return vec![plain(len)];
    }

    let (disp_start, disp_end) = match masked_map {
        Some(map) => (
            orig_to_masked_offset(map, overlap_start - orig_range.start),
            orig_to_masked_offset(map, overlap_end - orig_range.start),
        ),
        None => (
            overlap_start - orig_range.start,
            overlap_end - orig_range.start,
        ),
    };
    let disp_start = disp_start.min(len);
    let disp_end = disp_end.min(len);
    if disp_start >= disp_end {
        return vec![plain(len)];
    }

    let mut runs = Vec::with_capacity(3);
    if disp_start > 0 {
        runs.push(plain(disp_start));
    }
    runs.push(TextRun {
        len: disp_end - disp_start,
        font: font.clone(),
        color,
        background_color: None,
        underline: Some(UnderlineStyle {
            thickness: px(1.), // px: IME composition underline hairline
            color: Some(color),
            wavy: false,
        }),
        strikethrough: None,
    });
    if disp_end < len {
        runs.push(plain(len - disp_end));
    }
    runs
}

impl TextLayout {
    /// Returns the index of the [`VisualRow`] owning `byte_offset`.
    pub(crate) fn row_index_for_offset(&self, byte_offset: usize) -> usize {
        let offset = byte_offset.min(self.text_len);
        for (idx, row) in self.rows.iter().enumerate() {
            if offset >= row.byte_range.start && offset < row.byte_range.end {
                return idx;
            }
            if offset == row.byte_range.end && row.ends_paragraph {
                return idx;
            }
        }
        self.rows.len().saturating_sub(1)
    }

    /// Computes content-space x coordinate of `byte_offset` inside `row`.
    pub(crate) fn x_for_offset_in_row(&self, row: &VisualRow, byte_offset: usize) -> Pixels {
        let offset = byte_offset.clamp(row.byte_range.start, row.byte_range.end);
        for item in &row.items {
            let range = item.byte_range();
            if offset <= range.start {
                return item.x();
            }
            if offset < range.end {
                return match item {
                    RowItem::Text {
                        byte_range,
                        x,
                        line,
                        masked_map,
                        ..
                    } => {
                        let local = offset - byte_range.start;
                        let disp = match masked_map.as_deref() {
                            Some(map) => orig_to_masked_offset(map, local),
                            None => local,
                        };
                        *x + line.x_for_index(disp)
                    }
                    RowItem::Token { x, width, .. } => {
                        if offset - range.start <= range.end - offset {
                            *x
                        } else {
                            *x + *width
                        }
                    }
                };
            }
            if offset == range.end {
                return item.x() + item.width();
            }
        }
        row.width
    }

    /// Resolves content-space `x` inside `row` to a UTF-8 byte offset, respecting atomic tokens.
    pub(crate) fn offset_for_x_in_row(
        &self,
        row: &VisualRow,
        x: Pixels,
        tokens: &[InlineTokenSpan],
    ) -> usize {
        if row.items.is_empty() || x <= Pixels::ZERO {
            return row.byte_range.start;
        }
        for item in &row.items {
            let start_x = item.x();
            let end_x = start_x + item.width();
            if x <= start_x {
                return item.byte_range().start;
            }
            if x <= end_x {
                return match item {
                    RowItem::Text {
                        byte_range,
                        line,
                        masked_map,
                        ..
                    } => {
                        let disp_idx = line.closest_index_for_x(x - start_x);
                        let local = match masked_map.as_deref() {
                            Some(map) => masked_to_orig_offset(map, disp_idx),
                            None => disp_idx.min(byte_range.end - byte_range.start),
                        };
                        snap_nearest(tokens, byte_range.start + local)
                    }
                    RowItem::Token { byte_range, .. } => {
                        let mid = start_x + item.width() * 0.5;
                        if x < mid {
                            byte_range.start
                        } else {
                            byte_range.end
                        }
                    }
                };
            }
        }
        snap_nearest(tokens, row.byte_range.end)
    }

    /// Resolves a window-space point to the closest UTF-8 byte offset in the document.
    pub(crate) fn offset_for_point(
        &self,
        window_point: Point<Pixels>,
        tokens: &[InlineTokenSpan],
    ) -> usize {
        if self.rows.is_empty() {
            return 0;
        }
        let local_x = window_point.x - self.content_origin.x + self.scroll_offset.x;
        let local_y = window_point.y - self.content_origin.y + self.scroll_offset.y;

        let row = if local_y <= Pixels::ZERO {
            &self.rows[0]
        } else {
            self.rows
                .iter()
                .find(|r| local_y >= r.y && local_y < r.y + r.height)
                .unwrap_or_else(|| self.rows.last().expect("rows non-empty"))
        };
        self.offset_for_x_in_row(row, local_x, tokens)
    }

    /// Returns the window-space caret rectangle for `byte_offset`.
    pub(crate) fn caret_bounds(&self, byte_offset: usize) -> Bounds<Pixels> {
        let row_idx = self.row_index_for_offset(byte_offset);
        let Some(row) = self.rows.get(row_idx) else {
            return Bounds::new(
                self.content_origin,
                size(px(CARET_WIDTH_PX), self.line_height), // px: caret thickness
            );
        };
        let x = self.x_for_offset_in_row(row, byte_offset);
        Bounds::new(
            point(
                self.content_origin.x - self.scroll_offset.x + x,
                self.content_origin.y - self.scroll_offset.y + row.y,
            ),
            size(px(CARET_WIDTH_PX), row.height), // px: caret thickness
        )
    }

    /// Returns the window-space bounding rectangle covering `range`.
    pub(crate) fn range_to_bounds(&self, range: &Range<usize>) -> Option<Bounds<Pixels>> {
        if self.rows.is_empty() {
            return None;
        }
        let start = range.start.min(self.text_len);
        let end = range.end.min(self.text_len);
        if start >= end {
            return Some(self.caret_bounds(start));
        }

        let start_row_idx = self.row_index_for_offset(start);
        let end_row_idx = self.row_index_for_offset(end);
        let start_row = &self.rows[start_row_idx];
        let end_row = &self.rows[end_row_idx];

        let origin_x = self.content_origin.x - self.scroll_offset.x;
        let origin_y = self.content_origin.y - self.scroll_offset.y;

        if start_row_idx == end_row_idx {
            let x1 = self.x_for_offset_in_row(start_row, start);
            let x2 = self.x_for_offset_in_row(start_row, end);
            return Some(Bounds::new(
                point(origin_x + x1, origin_y + start_row.y),
                size((x2 - x1).max(px(0.)), start_row.height), // px: non-negative width
            ));
        }

        let mut min_x = self.x_for_offset_in_row(start_row, start);
        let mut max_x = start_row.width;
        for row in &self.rows[start_row_idx + 1..end_row_idx] {
            min_x = min_x.min(px(0.)); // px: row start
            max_x = max_x.max(row.width);
        }
        min_x = min_x.min(px(0.)); // px: row start
        max_x = max_x.max(self.x_for_offset_in_row(end_row, end));
        let top = origin_y + start_row.y;
        let bottom = origin_y + end_row.y + end_row.height;
        Some(Bounds::new(
            point(origin_x + min_x, top),
            size((max_x - min_x).max(px(0.)), bottom - top), // px: non-negative width
        ))
    }

    /// Returns one window-space highlight rectangle per visual row overlapped by `range`.
    pub(crate) fn selection_rects(&self, range: &Range<usize>) -> Vec<Bounds<Pixels>> {
        if self.rows.is_empty() || range.start >= range.end {
            return Vec::new();
        }
        let start = range.start.min(self.text_len);
        let end = range.end.min(self.text_len);
        let start_row_idx = self.row_index_for_offset(start);
        let end_row_idx = self.row_index_for_offset(end);
        let origin_x = self.content_origin.x - self.scroll_offset.x;
        let origin_y = self.content_origin.y - self.scroll_offset.y;
        let newline_stub = self.line_height * 0.35;

        let mut rects = Vec::with_capacity(end_row_idx - start_row_idx + 1);
        for (idx, row) in self
            .rows
            .iter()
            .enumerate()
            .skip(start_row_idx)
            .take(end_row_idx - start_row_idx + 1)
        {
            let x1 = if idx == start_row_idx {
                self.x_for_offset_in_row(row, start)
            } else {
                px(0.) // px: continuation row start
            };
            let x2 = if idx == end_row_idx {
                self.x_for_offset_in_row(row, end)
            } else if row.ends_paragraph {
                row.width + newline_stub
            } else {
                row.width
            };
            if x2 > x1 {
                rects.push(Bounds::new(
                    point(origin_x + x1, origin_y + row.y),
                    size(x2 - x1, row.height),
                ));
            }
        }
        rects
    }

    /// Moves `byte_offset` one visual row up (`delta = -1`) or down (`delta = 1`), preserving
    /// `preferred_x` across shorter rows. Returns `(new_offset, resolved_preferred_x)`.
    pub(crate) fn move_vertical(
        &self,
        byte_offset: usize,
        delta: isize,
        preferred_x: Option<Pixels>,
        tokens: &[InlineTokenSpan],
    ) -> (usize, Pixels) {
        let row_idx = self.row_index_for_offset(byte_offset);
        let cur_row = &self.rows[row_idx];
        let target_x =
            preferred_x.unwrap_or_else(|| self.x_for_offset_in_row(cur_row, byte_offset));
        if delta < 0 {
            if row_idx == 0 {
                return (0, target_x);
            }
            let target_row = &self.rows[row_idx - 1];
            (
                self.offset_for_x_in_row(target_row, target_x, tokens),
                target_x,
            )
        } else {
            if row_idx + 1 >= self.rows.len() {
                return (self.text_len, target_x);
            }
            let target_row = &self.rows[row_idx + 1];
            (
                self.offset_for_x_in_row(target_row, target_x, tokens),
                target_x,
            )
        }
    }
}
