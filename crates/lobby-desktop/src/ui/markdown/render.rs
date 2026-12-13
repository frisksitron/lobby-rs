//! Block and inline GPUI element renderers for [super::MarkdownView].

use std::{ops::Range, rc::Rc};

use gpui::{
    AnyElement, App, DefiniteLength, Font, FontStyle, FontWeight, Hsla, InteractiveElement as _,
    IntoElement, ParentElement as _, Pixels, SharedString, StrikethroughStyle, StyleRefinement,
    Styled as _, TextRun, UnderlineStyle, Window, div, prelude::FluentBuilder as _, px,
};

use super::{
    Block, BlockSelection, Inline, InlineRenderContext, InlineSegment, InlineWidget, LinkSpan,
    RenderState, RichTextElement, SelectableBlock, TableAlign, highlight_to_runs,
    inlines_to_markdown, inlines_to_plain_text, style::QUOTE_BAR_W,
};
use crate::scale::u;
use crate::ui::{style::StyledExt as _, theme::Theme};

pub(super) fn collect_selectable_blocks(blocks: &[Block], out: &mut Vec<SelectableBlock>) {
    for block in blocks {
        match block {
            Block::Heading { level, inlines } => {
                let plain = inlines_to_plain_text(inlines);
                let hashes = "#".repeat(usize::from(*level));
                let md = format!("{hashes} {}", inlines_to_markdown(inlines));
                out.push(SelectableBlock {
                    plain,
                    markdown: md,
                });
            }
            Block::Paragraph(inlines) => {
                out.push(SelectableBlock {
                    plain: inlines_to_plain_text(inlines),
                    markdown: inlines_to_markdown(inlines),
                });
            }
            Block::CodeBlock { lang, code } => {
                let fence = lang.as_deref().unwrap_or("");
                out.push(SelectableBlock {
                    plain: code.clone(),
                    markdown: format!("```{fence}\n{code}\n```"),
                });
            }
            Block::Blockquote(inner) => collect_selectable_blocks(inner, out),
            Block::List { items, .. } => {
                for item in items {
                    collect_selectable_blocks(&item.blocks, out);
                }
            }
            Block::ThematicBreak => {}
            Block::Table { header, rows, .. } => {
                for cell in header {
                    out.push(SelectableBlock {
                        plain: inlines_to_plain_text(cell),
                        markdown: inlines_to_markdown(cell),
                    });
                }
                for row in rows {
                    for cell in row {
                        out.push(SelectableBlock {
                            plain: inlines_to_plain_text(cell),
                            markdown: inlines_to_markdown(cell),
                        });
                    }
                }
            }
        }
    }
}

pub(super) fn render_block(
    block: &Block,
    state: &mut RenderState<'_>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    match block {
        Block::Heading { level, inlines } => render_heading(*level, inlines, state, window, cx),
        Block::Paragraph(inlines) => {
            let block_ix = state.block_cursor;
            state.block_cursor += 1;
            render_inlines_element(
                inlines,
                block_ix,
                state.resolved.base_font.clone(),
                state.resolved.font_size,
                state.resolved.line_height,
                state.resolved.foreground,
                state,
                window,
                cx,
            )
            .into_any_element()
        }
        Block::CodeBlock { lang, code } => {
            let block_ix = state.block_cursor;
            state.block_cursor += 1;
            render_code_block(lang.as_deref(), code, block_ix, state, cx)
        }
        Block::Blockquote(inner) => {
            let children: Vec<AnyElement> = inner
                .iter()
                .map(|b| render_block(b, state, window, cx))
                .collect();
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(state.resolved.paragraph_gap)
                .pl(u(10.))
                .border_l(u(QUOTE_BAR_W))
                .border_color(state.resolved.border.opacity(2.5))
                .text_color(state.resolved.muted_foreground)
                .children(children)
                .into_any_element()
        }
        Block::List {
            ordered,
            start,
            items,
        } => {
            let start_num = start.unwrap_or(1);
            let mut list_el = div().flex().flex_col().min_w_0().gap(u(2.));
            for (ix, item) in items.iter().enumerate() {
                let marker = if let Some(checked) = item.checked {
                    if checked {
                        "☑".to_owned()
                    } else {
                        "☐".to_owned()
                    }
                } else if *ordered {
                    format!("{}.", start_num + ix as u32)
                } else {
                    "•".to_owned()
                };
                let item_blocks: Vec<AnyElement> = item
                    .blocks
                    .iter()
                    .map(|b| render_block(b, state, window, cx))
                    .collect();
                list_el = list_el.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_start()
                        .min_w_0()
                        .gap(u(6.))
                        .child(
                            div()
                                .flex_shrink_0()
                                .min_w(u(14.))
                                .text_color(state.resolved.muted_foreground)
                                .text_size(state.resolved.font_size)
                                .line_height(DefiniteLength::Absolute(
                                    state.resolved.line_height.into(),
                                ))
                                .child(marker),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(state.resolved.paragraph_gap)
                                .children(item_blocks),
                        ),
                );
            }
            list_el.into_any_element()
        }
        Block::ThematicBreak => div()
            .w_full()
            .h(px(1.)) // px: thematic break hairline rule
            .my(u(4.))
            .bg(state.resolved.border)
            .into_any_element(),
        Block::Table {
            alignments,
            header,
            rows,
        } => render_table(alignments, header, rows, state, window, cx),
    }
}

fn render_heading(
    level: u8,
    inlines: &[Inline],
    state: &mut RenderState<'_>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let block_ix = state.block_cursor;
    state.block_cursor += 1;

    let heading_style = state
        .resolved
        .heading
        .as_ref()
        .map(|f| f(level))
        .unwrap_or_else(|| {
            let scale = match level {
                1 => 1.4,
                2 => 1.25,
                3 => 1.12,
                _ => 1.,
            };
            StyleRefinement::default().text_size(state.resolved.font_size * scale)
        });

    let rem = window.rem_size();
    let heading_size = heading_style
        .text
        .font_size
        .map(|s| s.to_pixels(rem))
        .unwrap_or(state.resolved.font_size);
    let heading_lh = heading_style
        .text
        .line_height
        .map(|lh| lh.to_pixels(heading_size.into(), rem))
        .unwrap_or_else(|| heading_size * 1.3);

    let mut heading_font = state.resolved.base_font.clone();
    heading_font.weight = heading_style
        .text
        .font_weight
        .unwrap_or(FontWeight::SEMIBOLD);

    let el = render_inlines_element(
        inlines,
        block_ix,
        heading_font,
        heading_size,
        heading_lh,
        heading_style
            .text
            .color
            .unwrap_or(state.resolved.foreground),
        state,
        window,
        cx,
    );
    div()
        .min_w_0()
        .refine_style(&heading_style)
        .child(el)
        .into_any_element()
}

fn render_code_block(
    lang: Option<&str>,
    code: &str,
    block_ix: usize,
    state: &mut RenderState<'_>,
    cx: &App,
) -> AnyElement {
    let runs = {
        let mut cached_runs = state.code_runs.borrow_mut();
        cached_runs
            .entry(block_ix)
            .or_insert_with(|| {
                let fallback_theme;
                let theme = match cx.try_global::<Theme>() {
                    Some(t) => t,
                    None => {
                        fallback_theme = Theme::default();
                        &fallback_theme
                    }
                };
                let code_fg = theme
                    .highlight_theme
                    .editor_foreground
                    .unwrap_or(state.resolved.foreground);
                highlight_to_runs(
                    code,
                    lang,
                    state.resolved.mono_font.clone(),
                    code_fg,
                    &theme.highlight_theme,
                )
            })
            .clone()
    };
    let cache = state.cache_for(block_ix);

    let code_lh = state.resolved.mono_font_size * 1.45;
    let selection = state.selectable.then(|| BlockSelection {
        view_id: state.view_id.clone(),
        block_ix,
        total_blocks: state.total_blocks,
        format: state.selection_format,
        selection_color: state.resolved.selection,
        all_blocks: Rc::clone(&state.all_blocks),
        focus_handle: state.focus_handle.clone(),
    });

    let rich = RichTextElement::new(SharedString::from(code.to_owned()), runs)
        .with_cache(cache)
        .selection(selection)
        .wrap_text(true)
        .text_size(state.resolved.mono_font_size)
        .line_height(DefiniteLength::Absolute(code_lh.into()));

    let lang_label = lang.filter(|l| !l.trim().is_empty());
    div()
        .w_full()
        .min_w_0()
        .when(lang_label.is_some(), |d| d.flex().flex_col())
        .bg(state.resolved.code_background)
        .border_1()
        .border_color(state.resolved.border)
        .refine_style(&state.resolved.code_block)
        .when_some(lang_label, |d, label| {
            d.child(
                div()
                    .text_xs()
                    .text_color(state.resolved.muted_foreground)
                    .mb(u(3.))
                    .child(label.to_owned()),
            )
        })
        .child(rich)
        .into_any_element()
}

fn render_table(
    alignments: &[TableAlign],
    header: &[Vec<Inline>],
    rows: &[Vec<Vec<Inline>>],
    state: &mut RenderState<'_>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let border = state.resolved.border;
    let hover_bg = state.resolved.table_row_hover;
    let mut table = div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .border_1()
        .border_color(border)
        .overflow_hidden()
        .refine_style(&state.resolved.table);

    if !header.is_empty() {
        let mut head_row = div()
            .flex()
            .flex_row()
            .w_full()
            .border_b_1()
            .border_color(border)
            .refine_style(&state.resolved.table_head);
        for (col_ix, cell) in header.iter().enumerate() {
            let block_ix = state.block_cursor;
            state.block_cursor += 1;
            let mut bold_font = state.resolved.base_font.clone();
            bold_font.weight = FontWeight::SEMIBOLD;
            let el = render_inlines_element(
                cell,
                block_ix,
                bold_font,
                state.resolved.font_size,
                state.resolved.line_height,
                state.resolved.foreground,
                state,
                window,
                cx,
            );
            head_row = head_row.child(table_cell_wrapper(
                el,
                alignments.get(col_ix).copied().unwrap_or_default(),
            ));
        }
        table = table.child(head_row);
    }

    for (row_ix, row) in rows.iter().enumerate() {
        let mut row_el = div()
            .flex()
            .flex_row()
            .w_full()
            .when(row_ix + 1 < rows.len(), |d| {
                d.border_b_1().border_color(border)
            })
            .hover(move |s| s.bg(hover_bg));
        for (col_ix, cell) in row.iter().enumerate() {
            let block_ix = state.block_cursor;
            state.block_cursor += 1;
            let el = render_inlines_element(
                cell,
                block_ix,
                state.resolved.base_font.clone(),
                state.resolved.font_size,
                state.resolved.line_height,
                state.resolved.foreground,
                state,
                window,
                cx,
            );
            row_el = row_el.child(table_cell_wrapper(
                el,
                alignments.get(col_ix).copied().unwrap_or_default(),
            ));
        }
        table = table.child(row_el);
    }

    table.into_any_element()
}

fn table_cell_wrapper(child: RichTextElement, align: TableAlign) -> gpui::Div {
    div()
        .flex()
        .flex_1()
        .min_w_0()
        .px(u(8.))
        .py(u(4.))
        .map(|d| match align {
            TableAlign::Left => d.justify_start(),
            TableAlign::Center => d.justify_center(),
            TableAlign::Right => d.justify_end(),
        })
        .child(child)
}

struct InlineBuilder {
    text: String,
    runs: Vec<TextRun>,
    segments: Vec<InlineSegment>,
    widgets: Vec<InlineWidget>,
    links: Vec<LinkSpan>,
    inline_code_ranges: Vec<Range<usize>>,
    cur_seg_start: usize,
    cur_seg_text: String,
    cur_seg_runs: Vec<TextRun>,
}

impl InlineBuilder {
    fn new() -> Self {
        Self {
            text: String::new(),
            runs: Vec::new(),
            segments: Vec::new(),
            widgets: Vec::new(),
            links: Vec::new(),
            inline_code_ranges: Vec::new(),
            cur_seg_start: 0,
            cur_seg_text: String::new(),
            cur_seg_runs: Vec::new(),
        }
    }

    fn push_text(&mut self, s: &str, run_template: TextRun) {
        if s.is_empty() {
            return;
        }
        let mut run = run_template;
        run.len = s.len();
        self.text.push_str(s);
        self.runs.push(run.clone());
        self.cur_seg_text.push_str(s);
        self.cur_seg_runs.push(run);
    }

    fn flush_text_segment(&mut self) {
        if !self.cur_seg_text.is_empty() {
            let text = SharedString::from(std::mem::take(&mut self.cur_seg_text));
            let runs = std::mem::take(&mut self.cur_seg_runs);
            self.segments.push(InlineSegment::Text {
                byte_start: self.cur_seg_start,
                text,
                runs,
            });
        }
        self.cur_seg_start = self.text.len();
    }

    fn push_widget(&mut self, plain_text: &str, element: AnyElement) {
        self.flush_text_segment();
        let start = self.text.len();
        self.text.push_str(plain_text);
        let end = self.text.len();
        let widget_ix = self.widgets.len();
        self.widgets.push(InlineWidget {
            byte_range: start..end,
            element,
        });
        self.segments.push(InlineSegment::Widget {
            byte_range: start..end,
            widget_ix,
        });
        self.cur_seg_start = end;
    }

    fn finish_segments(&mut self) {
        self.flush_text_segment();
    }
}

#[allow(clippy::too_many_arguments)]
fn render_inlines_element(
    inlines: &[Inline],
    block_ix: usize,
    base_font: Font,
    font_size: Pixels,
    line_height: Pixels,
    foreground: Hsla,
    state: &mut RenderState<'_>,
    window: &mut Window,
    cx: &mut App,
) -> RichTextElement {
    let mut b = InlineBuilder::new();
    let inline_ctx = InlineRenderContext::new(font_size, line_height, foreground);
    append_inlines_to_builder(
        inlines,
        &base_font,
        foreground,
        None,
        &inline_ctx,
        state,
        &mut b,
        window,
        cx,
    );
    b.finish_segments();

    let cache = state.cache_for(block_ix);

    let selection = state.selectable.then(|| BlockSelection {
        view_id: state.view_id.clone(),
        block_ix,
        total_blocks: state.total_blocks,
        format: state.selection_format,
        selection_color: state.resolved.selection,
        all_blocks: Rc::clone(&state.all_blocks),
        focus_handle: state.focus_handle.clone(),
    });

    let mut el = RichTextElement::new(SharedString::from(b.text), b.runs)
        .with_cache(cache)
        .links(b.links, state.resolved.link)
        .inline_code(
            b.inline_code_ranges,
            Some(state.resolved.inline_code_bg),
            state.resolved.inline_code_radius,
        )
        .selection(selection)
        .on_link_click(state.on_link_click.clone())
        .text_size(font_size)
        .line_height(DefiniteLength::Absolute(line_height.into()));

    if !b.widgets.is_empty() {
        el = el.inline_widgets(b.segments, b.widgets);
    }
    el
}

#[allow(clippy::too_many_arguments)]
fn append_inlines_to_builder(
    inlines: &[Inline],
    base_font: &Font,
    foreground: Hsla,
    active_link: Option<&str>,
    inline_ctx: &InlineRenderContext,
    state: &RenderState<'_>,
    b: &mut InlineBuilder,
    window: &mut Window,
    cx: &mut App,
) {
    for inline in inlines {
        match inline {
            Inline::Text { text, style } => {
                let mut f = base_font.clone();
                if style.bold {
                    f.weight = FontWeight::BOLD;
                }
                if style.italic {
                    f.style = FontStyle::Italic;
                }
                let color = if active_link.is_some() {
                    state.resolved.link
                } else {
                    foreground
                };
                let strikethrough = style.strikethrough.then(|| StrikethroughStyle {
                    thickness: px(1.), // px: strikethrough hairline
                    color: Some(color),
                });
                let underline = active_link.map(|_| UnderlineStyle {
                    thickness: px(1.), // px: subtle link underline when styled
                    color: Some(color.opacity(0.45)),
                    wavy: false,
                });
                let start = b.text.len();
                b.push_text(
                    text,
                    TextRun {
                        len: 0,
                        font: f,
                        color,
                        background_color: None,
                        underline,
                        strikethrough,
                    },
                );
                if let Some(url) = active_link {
                    let end = b.text.len();
                    if end > start {
                        b.links.push(LinkSpan {
                            range: start..end,
                            url: SharedString::from(url.to_owned()),
                        });
                    }
                }
            }
            Inline::Code(code) => {
                let start = b.text.len();
                let color = if active_link.is_some() {
                    state.resolved.link
                } else {
                    state.resolved.inline_code_fg.unwrap_or(foreground)
                };
                b.push_text(
                    code,
                    TextRun {
                        len: 0,
                        font: state.resolved.mono_font.clone(),
                        color,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    },
                );
                let end = b.text.len();
                if end > start {
                    b.inline_code_ranges.push(start..end);
                    if let Some(url) = active_link {
                        b.links.push(LinkSpan {
                            range: start..end,
                            url: SharedString::from(url.to_owned()),
                        });
                    }
                }
            }
            Inline::Link { url, children, .. } => {
                append_inlines_to_builder(
                    children,
                    base_font,
                    foreground,
                    Some(url.as_str()),
                    inline_ctx,
                    state,
                    b,
                    window,
                    cx,
                );
            }
            Inline::Image { alt, .. } => {
                if !alt.is_empty() {
                    b.push_text(
                        alt,
                        TextRun {
                            len: 0,
                            font: base_font.clone(),
                            color: state.resolved.muted_foreground,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        },
                    );
                }
            }
            Inline::SoftBreak => {
                b.push_text(
                    " ",
                    TextRun {
                        len: 0,
                        font: base_font.clone(),
                        color: foreground,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    },
                );
            }
            Inline::HardBreak => {
                b.push_text(
                    "\n",
                    TextRun {
                        len: 0,
                        font: base_font.clone(),
                        color: foreground,
                        background_color: None,
                        underline: None,
                        strikethrough: None,
                    },
                );
            }
            Inline::Custom(node) => {
                let rendered = state
                    .plugins
                    .iter()
                    .find(|p| p.name() == node.plugin())
                    .and_then(|p| p.render_inline(node, inline_ctx, window, cx));
                match rendered {
                    Some(inline_el) => b.push_widget(node.as_text(), inline_el.element),
                    None => b.push_text(
                        node.as_text(),
                        TextRun {
                            len: 0,
                            font: base_font.clone(),
                            color: foreground,
                            background_color: None,
                            underline: None,
                            strikethrough: None,
                        },
                    ),
                }
            }
        }
    }
}
