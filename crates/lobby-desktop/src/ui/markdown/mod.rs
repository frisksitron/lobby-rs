//! Self-owned GFM Markdown renderer directly on `gpui` with a shared layout cache,
//! inline plugin hooks (`@mentions`, 7TV emotes, search highlights), drag selection + copy,
//! and zero-dependency syntax highlighting.

pub mod highlight;
pub mod parse;
pub mod rich_text;
pub mod selection;

use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    hash::{Hash as _, Hasher as _},
    ops::Range,
    rc::Rc,
};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, DefiniteLength, DispatchPhase, ElementId, FocusHandle,
    Font, FontStyle, FontWeight, Global, HighlightStyle, Hsla, ImageSource,
    InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Rems, RenderOnce, SharedString, StrikethroughStyle,
    StyleRefinement, Styled, TextRun, UnderlineStyle, Window, WindowId, canvas, div, font,
    prelude::FluentBuilder as _, px, rems,
};
use rustc_hash::{FxHashMap, FxHasher};

use crate::scale::{CONTROL_RADIUS, u};
use crate::ui::{
    style::StyledExt as _,
    theme::{ActiveTheme as _, Theme},
};

pub use highlight::{Language, Token, TokenKind, highlight_to_runs, tokenize};
pub use parse::{
    Block, Inline, InlineElement, InlineRenderContext, InlineStyle, ListItemBlock, MarkdownNode,
    MarkdownParseContext, MarkdownPlugin, TableAlign, inlines_to_markdown, inlines_to_plain_text,
    markdown_ast, parse_markdown,
};
pub use rich_text::{
    BlockSelection, InlineSegment, InlineWidget, LinkClickCallback, LinkSpan, RichTextElement,
    RichTextLayoutCache,
};
pub use selection::{DocPoint, SelectableBlock, SelectionFormat, TextSelection};

use selection::SelectionStore;

/// Alias matching existing feed callers (`TextView::markdown(id, src)`).
pub type TextView = MarkdownView;

type HeadingStyleFn = Rc<dyn Fn(u8) -> StyleRefinement>;
type ImageSourceFn = Rc<dyn Fn(&str) -> ImageSource>;

const CODE_BLOCK_PAD_X: f32 = 10.;
/// Bounded per-window parsed Markdown + shaped-text cache so scrolling past thousands of messages
/// never leaks memory while visible rows skip re-parsing, re-highlighting, and re-shaping.
const MAX_CACHED_DOCS: usize = 128;

fn color_bits(color: Hsla) -> [u32; 4] {
    [
        color.h.to_bits(),
        color.s.to_bits(),
        color.l.to_bits(),
        color.a.to_bits(),
    ]
}

fn hash_plugins(plugins: &[Rc<dyn MarkdownPlugin>]) -> u64 {
    let mut hasher = FxHasher::default();
    plugins.len().hash(&mut hasher);
    for plugin in plugins {
        plugin.name().hash(&mut hasher);
        plugin.cache_key().hash(&mut hasher);
    }
    hasher.finish()
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct DocCacheKey {
    view_id: SharedString,
    source: SharedString,
    plugins_hash: u64,
    font_family: SharedString,
    mono_font_family: SharedString,
    font_weight_bits: u32,
    font_size_bits: u32,
    mono_font_size_bits: u32,
    fg_bits: [u32; 4],
    muted_bits: [u32; 4],
    link_bits: [u32; 4],
    dark: bool,
}

#[derive(Clone)]
struct CachedDoc {
    blocks: Rc<Vec<Block>>,
    selectable_blocks: Rc<Vec<SelectableBlock>>,
    block_caches: Vec<Rc<RefCell<RichTextLayoutCache>>>,
    code_runs: Rc<RefCell<FxHashMap<usize, Vec<TextRun>>>>,
}

#[derive(Default)]
struct WindowDocCache {
    /// One stable `FocusHandle` per `view_id` so sibling Markdown views never overwrite each
    /// other's GPUI dispatch node (which would break `Ctrl/Cmd+C` on all but the last message).
    focus_handles: FxHashMap<SharedString, FocusHandle>,
    entries: FxHashMap<DocCacheKey, CachedDoc>,
    order: VecDeque<DocCacheKey>,
}

impl WindowDocCache {
    fn get_or_parse(
        &mut self,
        key: DocCacheKey,
        source: &str,
        plugins: &[Rc<dyn MarkdownPlugin>],
    ) -> CachedDoc {
        if let Some(entry) = self.entries.get(&key) {
            return entry.clone();
        }
        let blocks = Rc::new(parse_markdown(source, plugins));
        let mut selectable = Vec::new();
        collect_selectable_blocks(&blocks, &mut selectable);
        let block_count = selectable.len();
        let selectable_blocks = Rc::new(selectable);
        let block_caches: Vec<_> = (0..block_count)
            .map(|_| Rc::new(RefCell::new(RichTextLayoutCache::default())))
            .collect();
        let code_runs = Rc::new(RefCell::new(FxHashMap::default()));
        let doc = CachedDoc {
            blocks,
            selectable_blocks,
            block_caches,
            code_runs,
        };

        self.entries.insert(key.clone(), doc.clone());
        self.order.push_back(key);
        while self.order.len() > MAX_CACHED_DOCS {
            if let Some(oldest) = self.order.pop_front() {
                self.entries.remove(&oldest);
                if !self.entries.keys().any(|k| k.view_id == oldest.view_id) {
                    self.focus_handles.remove(&oldest.view_id);
                }
            }
        }
        doc
    }
}

#[derive(Default)]
struct MarkdownDocCache {
    by_window: FxHashMap<WindowId, WindowDocCache>,
}

// global: bounded per-window parsed Markdown and shaped-text cache shared across list slots
impl Global for MarkdownDocCache {}

impl MarkdownDocCache {
    fn get_or_parse(
        window: &Window,
        cx: &mut App,
        key: DocCacheKey,
        source: &str,
        plugins: &[Rc<dyn MarkdownPlugin>],
        need_focus: bool,
    ) -> (CachedDoc, Option<FocusHandle>) {
        let wid = window.window_handle().window_id();
        if cx.try_global::<Self>().is_none() {
            cx.set_global(Self::default());
        }
        let needs_entry = !cx.global::<Self>().by_window.contains_key(&wid);
        if needs_entry {
            let open_windows: Vec<WindowId> = cx.windows().iter().map(|h| h.window_id()).collect();
            let by_window = &mut cx.global_mut::<Self>().by_window;
            by_window.retain(|id, _| open_windows.contains(id));
            by_window.insert(wid, WindowDocCache::default());
        }
        let view_id = key.view_id.clone();
        let needs_focus = need_focus
            && !cx
                .global::<Self>()
                .by_window
                .get(&wid)
                .is_some_and(|cache| cache.focus_handles.contains_key(&view_id));
        if needs_focus {
            let handle = cx.focus_handle();
            cx.global_mut::<Self>()
                .by_window
                .get_mut(&wid)
                .expect("inserted above")
                .focus_handles
                .insert(view_id.clone(), handle);
        }
        let win_cache = cx
            .global_mut::<Self>()
            .by_window
            .get_mut(&wid)
            .expect("inserted above");
        let focus = need_focus
            .then(|| win_cache.focus_handles.get(&view_id).cloned())
            .flatten();
        let doc = win_cache.get_or_parse(key, source, plugins);
        (doc, focus)
    }
}
const CODE_BLOCK_PAD_Y: f32 = 6.;
const CODE_BLOCK_RADIUS: f32 = CONTROL_RADIUS;
const INLINE_CODE_PAD: f32 = 4.;
const INLINE_CODE_RADIUS: f32 = crate::ui::nested_radius(CONTROL_RADIUS, INLINE_CODE_PAD);
const QUOTE_BAR_W: f32 = 3.;

/// Visual styling for [`MarkdownView`] / [`TextView`].
#[derive(Clone)]
pub struct TextViewStyle {
    pub foreground: Option<Hsla>,
    pub muted_foreground: Option<Hsla>,
    pub link: Option<Hsla>,
    pub selection: Option<Hsla>,
    pub code_background: Option<Hsla>,
    pub border: Option<Hsla>,
    pub paragraph_gap: Rems,
    pub heading: Option<HeadingStyleFn>,
    pub code_block: StyleRefinement,
    pub inline_code: HighlightStyle,
    pub inline_code_style: StyleRefinement,
    pub table: StyleRefinement,
    pub table_head: StyleRefinement,
    pub table_row_hover: Option<Hsla>,
    pub dark: bool,
}

impl Default for TextViewStyle {
    fn default() -> Self {
        Self {
            foreground: None,
            muted_foreground: None,
            link: None,
            selection: None,
            code_background: None,
            border: None,
            paragraph_gap: rems(0.5),
            heading: None,
            code_block: StyleRefinement::default()
                .rounded(u(CODE_BLOCK_RADIUS))
                .px(u(CODE_BLOCK_PAD_X))
                .py(u(CODE_BLOCK_PAD_Y)),
            inline_code: HighlightStyle::default(),
            inline_code_style: StyleRefinement::default()
                .px(u(INLINE_CODE_PAD))
                .rounded(u(INLINE_CODE_RADIUS)),
            table: StyleRefinement::default(),
            table_head: StyleRefinement::default(),
            table_row_hover: None,
            dark: true,
        }
    }
}

impl TextViewStyle {
    /// Builds defaults directly from the active [`Theme`].
    pub fn from_theme(cx: &App) -> Self {
        let theme = cx.theme();
        Self::default()
            .with_foreground(theme.foreground)
            .with_muted_foreground(theme.muted_foreground)
            .with_link(theme.link)
            .with_selection(theme.selection)
            .with_code_background(theme.muted)
            .with_border(theme.border)
            .with_inline_code(HighlightStyle {
                background_color: Some(theme.accent),
                ..Default::default()
            })
            .with_table_head(
                StyleRefinement::default()
                    .bg(theme.table_head)
                    .text_color(theme.table_head_foreground),
            )
            .with_table_row_hover(theme.table_hover)
            .with_dark(theme.is_dark())
    }

    pub fn with_foreground(mut self, color: Hsla) -> Self {
        self.foreground = Some(color);
        self
    }

    pub fn with_muted_foreground(mut self, color: Hsla) -> Self {
        self.muted_foreground = Some(color);
        self
    }

    pub fn with_link(mut self, color: Hsla) -> Self {
        self.link = Some(color);
        self
    }

    pub fn with_selection(mut self, color: Hsla) -> Self {
        self.selection = Some(color);
        self
    }

    pub fn with_code_background(mut self, color: Hsla) -> Self {
        self.code_background = Some(color);
        self
    }

    pub fn with_border(mut self, color: Hsla) -> Self {
        self.border = Some(color);
        self
    }

    pub fn with_paragraph_gap(mut self, gap: Rems) -> Self {
        self.paragraph_gap = gap;
        self
    }

    pub fn with_heading(mut self, f: impl Fn(u8) -> StyleRefinement + 'static) -> Self {
        self.heading = Some(Rc::new(f));
        self
    }

    pub fn with_code_block(mut self, style: StyleRefinement) -> Self {
        self.code_block = style;
        self
    }

    pub fn with_inline_code(mut self, style: HighlightStyle) -> Self {
        self.inline_code = style;
        self
    }

    pub fn with_inline_code_style(mut self, style: StyleRefinement) -> Self {
        self.inline_code_style = style;
        self
    }

    pub fn with_table(mut self, style: StyleRefinement) -> Self {
        self.table = style;
        self
    }

    pub fn with_table_head(mut self, style: StyleRefinement) -> Self {
        self.table_head = style;
        self
    }

    pub fn with_table_row_hover(mut self, color: Hsla) -> Self {
        self.table_row_hover = Some(color);
        self
    }

    pub fn with_dark(mut self, dark: bool) -> Self {
        self.dark = dark;
        self
    }
}

/// Self-owned GFM Markdown element directly on `gpui`.
pub type LayoutCaches = Rc<RefCell<Vec<Rc<RefCell<RichTextLayoutCache>>>>>;

#[derive(IntoElement)]
pub struct MarkdownView {
    id: ElementId,
    source: SharedString,
    selectable: bool,
    selection_format: SelectionFormat,
    plugins: Vec<Rc<dyn MarkdownPlugin>>,
    text_style: Option<TextViewStyle>,
    style: StyleRefinement,
    on_link_click: Option<LinkClickCallback>,
    image_source: Option<ImageSourceFn>,
    layout_caches: Option<LayoutCaches>,
}

impl MarkdownView {
    pub fn new(id: impl Into<ElementId>, source: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            source: source.into(),
            selectable: false,
            selection_format: SelectionFormat::Plain,
            plugins: Vec::new(),
            text_style: None,
            style: StyleRefinement::default(),
            on_link_click: None,
            image_source: None,
            layout_caches: None,
        }
    }

    /// Constructor matching `TextView::markdown(id, source)`.
    pub fn markdown(id: impl Into<ElementId>, source: impl Into<SharedString>) -> Self {
        Self::new(id, source)
    }

    pub fn selectable(mut self, selectable: bool) -> Self {
        self.selectable = selectable;
        self
    }

    pub fn selection_format(mut self, format: SelectionFormat) -> Self {
        self.selection_format = format;
        self
    }

    pub fn plugin(mut self, plugin: impl MarkdownPlugin + 'static) -> Self {
        self.plugins.push(Rc::new(plugin));
        self
    }

    pub fn style(mut self, style: TextViewStyle) -> Self {
        self.text_style = Some(style);
        self
    }

    pub fn on_link_click(
        mut self,
        callback: impl Fn(&str, &ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_link_click = Some(Rc::new(callback));
        self
    }

    pub fn image_source(mut self, resolver: impl Fn(&str) -> ImageSource + 'static) -> Self {
        self.image_source = Some(Rc::new(resolver));
        self
    }

    /// Optional shared cache collector for tests or callers inspecting per-block layout caches.
    pub fn with_layout_caches(mut self, caches: LayoutCaches) -> Self {
        self.layout_caches = Some(caches);
        self
    }
}

impl Styled for MarkdownView {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

struct ResolvedStyle {
    foreground: Hsla,
    muted_foreground: Hsla,
    link: Hsla,
    selection: Hsla,
    code_background: Hsla,
    inline_code_bg: Hsla,
    inline_code_fg: Option<Hsla>,
    border: Hsla,
    paragraph_gap: Rems,
    heading: Option<HeadingStyleFn>,
    code_block: StyleRefinement,
    table: StyleRefinement,
    table_head: StyleRefinement,
    table_row_hover: Hsla,
    base_font: Font,
    mono_font: Font,
    font_size: Pixels,
    line_height: Pixels,
    mono_font_size: Pixels,
    inline_code_radius: Pixels,
}

struct RenderState<'a> {
    view_id: SharedString,
    selectable: bool,
    selection_format: SelectionFormat,
    focus_handle: Option<FocusHandle>,
    plugins: &'a [Rc<dyn MarkdownPlugin>],
    on_link_click: &'a Option<LinkClickCallback>,
    resolved: &'a ResolvedStyle,
    all_blocks: Rc<Vec<SelectableBlock>>,
    block_cursor: usize,
    total_blocks: usize,
    reused_caches: Vec<Rc<RefCell<RichTextLayoutCache>>>,
    code_runs: Rc<RefCell<FxHashMap<usize, Vec<TextRun>>>>,
    caches: Vec<Rc<RefCell<RichTextLayoutCache>>>,
}

impl RenderState<'_> {
    fn cache_for(&mut self, block_ix: usize) -> Rc<RefCell<RichTextLayoutCache>> {
        let cache = self
            .reused_caches
            .get(block_ix)
            .cloned()
            .unwrap_or_else(|| Rc::new(RefCell::new(RichTextLayoutCache::default())));
        self.caches.push(Rc::clone(&cache));
        cache
    }
}

impl RenderOnce for MarkdownView {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let fallback_theme;
        let theme = match cx.try_global::<Theme>() {
            Some(t) => t,
            None => {
                fallback_theme = Theme::default();
                &fallback_theme
            }
        };
        let tv = self
            .text_style
            .unwrap_or_else(|| TextViewStyle::from_theme_ref(theme));

        let rem = window.rem_size();
        let inherited_text = window.text_style();
        let font_size = self
            .style
            .text
            .font_size
            .map(|s| s.to_pixels(rem))
            .unwrap_or_else(|| inherited_text.font_size.to_pixels(rem));
        let line_height = self
            .style
            .text
            .line_height
            .map(|lh| lh.to_pixels(font_size.into(), rem))
            .unwrap_or_else(|| inherited_text.line_height_in_pixels(rem));
        let base_weight = self.style.text.font_weight.unwrap_or(FontWeight::NORMAL);

        let mut base_font = font(theme.font_family.clone());
        base_font.weight = base_weight;
        let mono_font = font(theme.mono_font_family.clone());
        let mono_ratio = f32::from(theme.mono_font_size) / crate::scale::BASE_REM;
        let mono_font_size =
            font_size * (mono_ratio * (crate::scale::BASE_REM / 14.)).clamp(0.8, 0.95);

        let foreground = self
            .style
            .text
            .color
            .or(tv.foreground)
            .unwrap_or(theme.foreground);
        let inline_code_bg = tv.inline_code.background_color.unwrap_or(theme.accent);
        let inline_code_radius = u(INLINE_CODE_RADIUS).to_pixels(rem);

        let resolved = ResolvedStyle {
            foreground,
            muted_foreground: tv.muted_foreground.unwrap_or(theme.muted_foreground),
            link: tv.link.unwrap_or(theme.link),
            selection: tv.selection.unwrap_or(theme.selection),
            code_background: tv.code_background.unwrap_or(theme.muted),
            inline_code_bg,
            inline_code_fg: tv.inline_code.color,
            border: tv.border.unwrap_or(theme.border),
            paragraph_gap: tv.paragraph_gap,
            heading: tv.heading,
            code_block: tv.code_block,
            table: tv.table,
            table_head: tv.table_head,
            table_row_hover: tv.table_row_hover.unwrap_or(theme.table_hover),
            base_font,
            mono_font,
            font_size,
            line_height,
            mono_font_size,
            inline_code_radius,
        };

        let view_id = SharedString::from(self.id.to_string());
        let cache_key = DocCacheKey {
            view_id: view_id.clone(),
            source: self.source.clone(),
            plugins_hash: hash_plugins(&self.plugins),
            font_family: resolved.base_font.family.clone(),
            mono_font_family: resolved.mono_font.family.clone(),
            font_weight_bits: resolved.base_font.weight.0.to_bits(),
            font_size_bits: f32::from(font_size).to_bits(),
            mono_font_size_bits: f32::from(mono_font_size).to_bits(),
            fg_bits: color_bits(resolved.foreground),
            muted_bits: color_bits(resolved.muted_foreground),
            link_bits: color_bits(resolved.link),
            dark: tv.dark,
        };
        let (
            CachedDoc {
                blocks,
                selectable_blocks: all_blocks,
                block_caches: reused_caches,
                code_runs,
            },
            focus_handle,
        ) = MarkdownDocCache::get_or_parse(
            window,
            cx,
            cache_key,
            &self.source,
            &self.plugins,
            self.selectable,
        );
        let total_blocks = all_blocks.len();

        if self.selectable {
            SelectionStore::refresh_blocks(window, cx, &view_id, &all_blocks);
        }

        let mut state = RenderState {
            view_id: view_id.clone(),
            selectable: self.selectable,
            selection_format: self.selection_format,
            focus_handle: focus_handle.clone(),
            plugins: &self.plugins,
            on_link_click: &self.on_link_click,
            resolved: &resolved,
            all_blocks,
            block_cursor: 0,
            total_blocks,
            reused_caches,
            code_runs,
            caches: Vec::new(),
        };

        let rendered: Vec<AnyElement> = blocks
            .iter()
            .map(|b| render_block(b, &mut state, window, cx))
            .collect();

        if let Some(target) = self.layout_caches {
            *target.borrow_mut() = state.caches;
        }

        let mut container = div()
            .relative()
            .flex()
            .flex_col()
            .min_w_0()
            .gap(resolved.paragraph_gap)
            .refine_style(&self.style)
            .children(rendered);

        // One view-level focusable wrapper + overlay handles Ctrl/Cmd+C and outside clicks.
        if let Some(focus) = focus_handle {
            let bounds_cell = Rc::new(Cell::new(None::<Bounds<Pixels>>));
            let bounds_prepaint = Rc::clone(&bounds_cell);
            let bounds_paint = Rc::clone(&bounds_cell);
            let vid_click = view_id.clone();
            let vid_key = view_id;
            container = container
                .track_focus(&focus)
                .on_key_down(move |ev: &KeyDownEvent, window, cx| {
                    let is_copy = ev.keystroke.modifiers.secondary(cx)
                        && ev.keystroke.key.eq_ignore_ascii_case("c");
                    if is_copy
                        && SelectionStore::has_view_selection(window, cx, &vid_key)
                        && TextSelection::copy_selected(window, cx)
                    {
                        cx.stop_propagation();
                    }
                })
                .child(
                    canvas(
                        move |bounds, _window, _cx| {
                            bounds_prepaint.set(Some(bounds));
                        },
                        move |_bounds, (), window, _cx| {
                            let b_click = Rc::clone(&bounds_paint);
                            let vid = vid_click.clone();
                            window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                                if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left
                                {
                                    return;
                                }
                                if let Some(view_bounds) = b_click.get()
                                    && !view_bounds.contains(&ev.position)
                                    && SelectionStore::clear_for_view(window, cx, &vid)
                                {
                                    window.refresh();
                                }
                            });
                        },
                    )
                    .absolute()
                    .inset_0(),
                );
        }

        container
    }
}

impl TextViewStyle {
    fn from_theme_ref(theme: &Theme) -> Self {
        Self::default()
            .with_foreground(theme.foreground)
            .with_muted_foreground(theme.muted_foreground)
            .with_link(theme.link)
            .with_selection(theme.selection)
            .with_code_background(theme.muted)
            .with_border(theme.border)
            .with_inline_code(HighlightStyle {
                background_color: Some(theme.accent),
                ..Default::default()
            })
            .with_table_head(
                StyleRefinement::default()
                    .bg(theme.table_head)
                    .text_color(theme.table_head_foreground),
            )
            .with_table_row_hover(theme.table_hover)
            .with_dark(theme.is_dark())
    }
}

fn collect_selectable_blocks(blocks: &[Block], out: &mut Vec<SelectableBlock>) {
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

fn render_block(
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

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{
        Context, Keystroke, Modifiers, MouseMoveEvent, MouseUpEvent, PlatformInput, Render,
        TestAppContext, point, px,
    };

    struct MentionTestPlugin;

    impl MarkdownPlugin for MentionTestPlugin {
        fn name(&self) -> &str {
            "test-mention"
        }

        fn parse(
            &self,
            node: &markdown_ast::Node,
            _: &MarkdownParseContext<'_>,
        ) -> Option<MarkdownNode> {
            let markdown_ast::Node::Link(link) = node else {
                return None;
            };
            let target = link.url.strip_prefix("lobby-mention:")?;
            Some(MarkdownNode::new("test-mention", target.to_owned()).text(format!("@{target}")))
        }

        fn render_inline(
            &self,
            node: &MarkdownNode,
            context: &InlineRenderContext,
            _: &mut Window,
            _: &mut App,
        ) -> Option<InlineElement> {
            Some(InlineElement::new(
                div()
                    .px(px(4.))
                    .h(context.line_height())
                    .child(node.as_text().to_owned()),
            ))
        }
    }

    struct SearchHitTestPlugin;

    impl MarkdownPlugin for SearchHitTestPlugin {
        fn name(&self) -> &str {
            "lobby-hit"
        }

        fn parse(
            &self,
            node: &markdown_ast::Node,
            _: &MarkdownParseContext<'_>,
        ) -> Option<MarkdownNode> {
            let markdown_ast::Node::Link(link) = node else {
                return None;
            };
            if link.url != "lobby-hit:" {
                return None;
            }
            let text: String = link
                .children
                .iter()
                .filter_map(|c| match c {
                    markdown_ast::Node::Text(t) => Some(t.value.as_str()),
                    _ => None,
                })
                .collect();
            Some(MarkdownNode::new("lobby-hit", ()).text(text))
        }

        fn render_inline(
            &self,
            node: &MarkdownNode,
            context: &InlineRenderContext,
            _: &mut Window,
            cx: &mut App,
        ) -> Option<InlineElement> {
            Some(InlineElement::new(
                div()
                    .bg(cx.theme().warning.opacity(0.3))
                    .h(context.line_height())
                    .child(node.as_text().to_owned()),
            ))
        }
    }

    struct MarkdownHost {
        source: SharedString,
        caches: Rc<RefCell<Vec<Rc<RefCell<RichTextLayoutCache>>>>>,
        clicked_urls: Rc<RefCell<Vec<String>>>,
        with_plugins: bool,
    }

    impl Render for MarkdownHost {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let urls = Rc::clone(&self.clicked_urls);
            let mut view = TextView::markdown("md-test", self.source.clone())
                .selectable(true)
                .selection_format(SelectionFormat::Plain)
                .style(TextViewStyle::from_theme(cx))
                .with_layout_caches(Rc::clone(&self.caches))
                .on_link_click(move |url, click, _, _| {
                    if !click.is_right_click() {
                        urls.borrow_mut().push(url.to_owned());
                    }
                });
            if self.with_plugins {
                view = view.plugin(MentionTestPlugin).plugin(SearchHitTestPlugin);
            }
            div().w(px(400.)).p(px(12.)).child(view)
        }
    }

    #[gpui::test]
    fn renders_markdown_blocks_and_shapes_each_block_once(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let caches = Rc::new(RefCell::new(Vec::new()));
        let clicked = Rc::new(RefCell::new(Vec::new()));
        let md = "\
# Heading One

Paragraph with **bold**, *italic*, ~~strike~~, `inline`, and [Lobby](https://lobby.test).

> A quoted line

- item one
- item two

```rust
pub fn hello() -> usize { 42 }
```
";
        let (_, visual) = cx.add_window_view({
            let caches = Rc::clone(&caches);
            let clicked = Rc::clone(&clicked);
            move |_, _| MarkdownHost {
                source: md.into(),
                caches,
                clicked_urls: clicked,
                with_plugins: false,
            }
        });
        visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });

        let list = caches.borrow();
        // Heading, paragraph, quote paragraph, 2 list items, code block = 6 blocks.
        assert_eq!(list.len(), 6);
        for (ix, cache) in list.iter().enumerate() {
            let c = cache.borrow();
            assert!(c.bounds().is_some(), "block {ix} was prepainted");
            assert_eq!(
                c.shape_count(),
                1,
                "block {ix} shaped once (zero double shaping)"
            );
        }
    }

    #[gpui::test]
    fn shared_cache_handles_drag_selection_copy_and_link_clicks(cx: &mut TestAppContext) {
        cx.update(Theme::init);
        let caches = Rc::new(RefCell::new(Vec::new()));
        let clicked = Rc::new(RefCell::new(Vec::new()));
        let md = "Hello Lobby world\n\nSecond paragraph [open](https://example.test)";

        let (_, visual) = cx.add_window_view({
            let caches = Rc::clone(&caches);
            let clicked = Rc::clone(&clicked);
            move |_, _| MarkdownHost {
                source: md.into(),
                caches,
                clicked_urls: clicked,
                with_plugins: false,
            }
        });
        visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });

        let (b0, b1) = {
            let list = caches.borrow();
            (
                list[0].borrow().bounds().expect("block 0 bounds"),
                list[1].borrow().bounds().expect("block 1 bounds"),
            )
        };

        // Drag from start of block 0 across to end of block 1.
        let start = point(b0.origin.x + px(1.), b0.center().y);
        let end = point(b1.right() - px(1.), b1.center().y);
        visual.update(|window, cx| {
            let mods = Modifiers::default();
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: start,
                    modifiers: mods,
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: end,
                    pressed_button: Some(MouseButton::Left),
                    modifiers: mods,
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: end,
                    modifiers: mods,
                    click_count: 1,
                }),
                cx,
            );
            let selected = TextSelection::selected_text(window, cx);
            assert!(
                selected.contains("Hello Lobby world"),
                "expected first paragraph in selection, got {selected:?}"
            );
            assert!(
                selected.contains("Second paragraph"),
                "expected second paragraph in selection, got {selected:?}"
            );

            // Right-click preserves selection so context menus can copy it.
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Right,
                    position: b0.center(),
                    modifiers: mods,
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            assert!(TextSelection::has_selection(window, cx));

            // Secondary+C copies selection to clipboard.
            let copy_key = Keystroke {
                modifiers: Modifiers::secondary_key(cx),
                key: "c".into(),
                key_char: Some("c".into()),
            };
            window.dispatch_keystroke(copy_key, cx);
            let clip = cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .unwrap_or_default();
            assert_eq!(clip, selected);
        });

        // Clicking the link on block 1 fires `on_link_click` on left click, ignored on right click.
        let link_pt = {
            let list = caches.borrow();
            let rects = list[1].borrow().selection_rects(17..21);
            assert!(!rects.is_empty(), "link span has non-empty layout rect");
            rects[0].center()
        };
        visual.update(|window, cx| {
            let mods = Modifiers::default();
            for event in [
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: link_pt,
                    pressed_button: None,
                    modifiers: mods,
                }),
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: link_pt,
                    modifiers: mods,
                    click_count: 1,
                    first_mouse: false,
                }),
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: link_pt,
                    modifiers: mods,
                    click_count: 1,
                }),
            ] {
                window.dispatch_event(event, cx);
            }
        });
        assert_eq!(clicked.borrow().as_slice(), &["https://example.test"]);
    }

    #[gpui::test]
    fn renders_inline_plugins_mentions_and_search_highlights_with_selection(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        let caches = Rc::new(RefCell::new(Vec::new()));
        let clicked = Rc::new(RefCell::new(Vec::new()));
        let md = "Hey [@alice](lobby-mention:alice), check [fuel](lobby-hit:) now!";

        let (_, visual) = cx.add_window_view({
            let caches = Rc::clone(&caches);
            let clicked = Rc::clone(&clicked);
            move |_, _| MarkdownHost {
                source: md.into(),
                caches,
                clicked_urls: clicked,
                with_plugins: true,
            }
        });
        visual.update(|window, cx| {
            window.refresh();
            window.draw(cx).clear(cx);
        });

        let bounds = {
            let list = caches.borrow();
            assert_eq!(list.len(), 1);
            let c = list[0].borrow();
            assert_eq!(c.shape_count(), 1);
            c.bounds().expect("mixed block prepainted")
        };
        assert!(bounds.size.width > px(0.) && bounds.size.height > px(0.));

        // Triple-click selects the entire mixed paragraph including plugin plain text.
        visual.update(|window, cx| {
            let mods = Modifiers::default();
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: bounds.center(),
                    modifiers: mods,
                    click_count: 3,
                    first_mouse: false,
                }),
                cx,
            );
            let selected = TextSelection::selected_text(window, cx);
            assert_eq!(selected, "Hey @alice, check fuel now!");
        });
    }

    #[gpui::test]
    fn shrink_to_fit_and_trailing_widget_shape_once_across_frames_and_list_shifts(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        let caches = Rc::new(RefCell::new(Vec::new()));
        let slot = Rc::new(Cell::new(0usize));

        struct ShiftHost {
            caches: LayoutCaches,
            slot: Rc<Cell<usize>>,
        }

        impl Render for ShiftHost {
            fn render(
                &mut self,
                _window: &mut Window,
                _cx: &mut Context<Self>,
            ) -> impl IntoElement {
                let s = self.slot.get();
                div()
                    .w(px(640.))
                    .flex()
                    .flex_col()
                    .items_start()
                    .child(
                        div()
                            .id(SharedString::from(format!("list-slot-{s}")))
                            .flex()
                            .flex_col()
                            .max_w(px(520.))
                            .child(
                                MarkdownView::new(
                                    "msg-42-text",
                                    "Short shrink-to-fit message with trailing meta [@t](lobby-mention:t)",
                                )
                                .selectable(true)
                                .plugin(MentionTestPlugin)
                                .with_layout_caches(Rc::clone(&self.caches)),
                            ),
                    )
            }
        }

        let (_, visual) = cx.add_window_view({
            let caches = Rc::clone(&caches);
            let slot = Rc::clone(&slot);
            move |_, _| ShiftHost { caches, slot }
        });

        for frame in 0..5usize {
            slot.set(frame);
            visual.update(|window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            });
        }

        let list = caches.borrow();
        assert_eq!(list.len(), 1);
        assert_eq!(
            list[0].borrow().shape_count(),
            1,
            "shrink-to-fit paragraph with trailing widget must shape once across redraws and list index shifts"
        );
    }

    #[gpui::test]
    fn copy_shortcut_works_on_earlier_message_when_multiple_markdown_views_render(
        cx: &mut TestAppContext,
    ) {
        cx.update(Theme::init);
        let first_caches = Rc::new(RefCell::new(Vec::new()));

        struct TwoMessages {
            first_caches: LayoutCaches,
        }

        impl Render for TwoMessages {
            fn render(
                &mut self,
                _window: &mut Window,
                _cx: &mut Context<Self>,
            ) -> impl IntoElement {
                div()
                    .w(px(400.))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        MarkdownView::new("msg-first", "Alpha beta gamma")
                            .selectable(true)
                            .with_layout_caches(Rc::clone(&self.first_caches)),
                    )
                    .child(MarkdownView::new("msg-second", "Delta epsilon").selectable(true))
            }
        }

        let (_, visual) = cx.add_window_view({
            let first_caches = Rc::clone(&first_caches);
            move |_, _| TwoMessages { first_caches }
        });
        visual.update(|window, cx| {
            window.draw(cx).clear(cx);
        });

        let bounds = first_caches.borrow()[0]
            .borrow()
            .bounds()
            .expect("first message bounds");
        let mid_y = bounds.origin.y + bounds.size.height / 2.;
        visual.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: point(bounds.origin.x + px(4.), mid_y),
                    modifiers: Modifiers::default(),
                    click_count: 3,
                    first_mouse: false,
                }),
                cx,
            );
            let mut copy_mods = Modifiers::default();
            if cfg!(target_os = "macos") {
                copy_mods.platform = true;
            } else {
                copy_mods.control = true;
            }
            window.dispatch_event(
                PlatformInput::KeyDown(KeyDownEvent {
                    keystroke: Keystroke {
                        modifiers: copy_mods,
                        key: "c".into(),
                        key_char: None,
                    },
                    is_held: false,
                    prefer_character_input: false,
                }),
                cx,
            );
            assert_eq!(
                cx.read_from_clipboard().and_then(|item| item.text()),
                Some("Alpha beta gamma".into())
            );
        });
    }
}
