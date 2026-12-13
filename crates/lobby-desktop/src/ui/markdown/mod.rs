//! Self-owned GFM Markdown renderer directly on `gpui` with a shared layout cache,
//! inline plugin hooks (`@mentions`, 7TV emotes, search highlights), drag selection + copy,
//! and zero-dependency syntax highlighting.

pub mod highlight;
pub mod parse;
pub mod rich_text;
pub mod selection;

use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

use gpui::{
    AnyElement, App, Bounds, ClickEvent, DispatchPhase, ElementId, FocusHandle, Font, FontWeight,
    Hsla, InteractiveElement as _, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    ParentElement as _, Pixels, Rems, RenderOnce, SharedString, StyleRefinement, Styled, TextRun,
    Window, canvas, div, font,
};
use rustc_hash::FxHashMap;

use crate::scale::u;
use crate::ui::{style::StyledExt as _, theme::Theme};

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

const CODE_BLOCK_PAD_X: f32 = 10.;
mod cache;
mod render;
mod style;

use cache::{CachedDoc, DocCacheKey, MarkdownDocCache, color_bits, hash_plugins};
use render::{collect_selectable_blocks, render_block};
use style::INLINE_CODE_RADIUS;
pub use style::TextViewStyle;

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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::theme::ActiveTheme as _;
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
