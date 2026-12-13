//! GFM Markdown parser built on `markdown::to_mdast` with inline plugin hooks.

use std::{any::Any, rc::Rc};

use gpui::{AnyElement, App, Hsla, IntoElement, Pixels, Window};
use markdown::{ParseOptions, mdast::AlignKind, mdast::Node};

pub use markdown::mdast as markdown_ast;

/// Context passed to [`MarkdownPlugin::parse`].
pub struct MarkdownParseContext<'a> {
    source: &'a str,
}

impl<'a> MarkdownParseContext<'a> {
    pub fn new(source: &'a str) -> Self {
        Self { source }
    }

    pub fn source(&self) -> &'a str {
        self.source
    }
}

/// Custom parsed node emitted by a [`MarkdownPlugin`].
#[derive(Clone)]
pub struct MarkdownNode {
    plugin: &'static str,
    data: Rc<dyn Any>,
    text: String,
    markdown: Option<String>,
}

impl std::fmt::Debug for MarkdownNode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MarkdownNode")
            .field("plugin", &self.plugin)
            .field("text", &self.text)
            .field("markdown", &self.markdown)
            .finish()
    }
}

impl MarkdownNode {
    pub fn new<T: Any + 'static>(plugin: &'static str, data: T) -> Self {
        Self {
            plugin,
            data: Rc::new(data),
            text: String::new(),
            markdown: None,
        }
    }

    /// Sets the plain-text representation used for selection and copy.
    pub fn text(mut self, text: impl Into<String>) -> Self {
        self.text = text.into();
        self
    }

    /// Sets the Markdown representation used when copying in Markdown format.
    pub fn markdown(mut self, markdown: impl Into<String>) -> Self {
        self.markdown = Some(markdown.into());
        self
    }

    pub fn plugin(&self) -> &str {
        self.plugin
    }

    pub fn as_text(&self) -> &str {
        &self.text
    }

    pub fn as_markdown(&self) -> &str {
        self.markdown.as_deref().unwrap_or(&self.text)
    }

    pub fn data<T: 'static>(&self) -> Option<&T> {
        self.data.downcast_ref::<T>()
    }
}

/// Typography metrics provided to [`MarkdownPlugin::render_inline`].
#[derive(Debug, Clone, Copy)]
pub struct InlineRenderContext {
    font_size: Pixels,
    line_height: Pixels,
    foreground: Hsla,
}

impl InlineRenderContext {
    pub fn new(font_size: Pixels, line_height: Pixels, foreground: Hsla) -> Self {
        Self {
            font_size,
            line_height,
            foreground,
        }
    }

    pub fn font_size(&self) -> Pixels {
        self.font_size
    }

    pub fn line_height(&self) -> Pixels {
        self.line_height
    }

    pub fn foreground(&self) -> Hsla {
        self.foreground
    }
}

/// Rendered inline element returned by [`MarkdownPlugin::render_inline`].
pub struct InlineElement {
    pub(crate) element: AnyElement,
}

impl InlineElement {
    pub fn new(element: impl IntoElement) -> Self {
        Self {
            element: element.into_any_element(),
        }
    }
}

/// Extension hook that intercepts Markdown AST nodes and renders custom inline elements
/// (such as `@mentions`, 7TV emotes, search highlights, or inline spacers).
pub trait MarkdownPlugin: 'static {
    fn name(&self) -> &str;

    /// Extra hash mixed into the document parse cache key when `parse()` depends on plugin state.
    fn cache_key(&self) -> u64 {
        0
    }

    fn parse(&self, node: &Node, ctx: &MarkdownParseContext<'_>) -> Option<MarkdownNode>;

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        window: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement>;
}

/// Text decoration flags accumulated while walking nested inline AST nodes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InlineStyle {
    pub bold: bool,
    pub italic: bool,
    pub strikethrough: bool,
}

/// Inline content inside a paragraph, heading, or table cell.
#[derive(Debug, Clone)]
pub enum Inline {
    Text {
        text: String,
        style: InlineStyle,
    },
    Code(String),
    Link {
        url: String,
        title: Option<String>,
        children: Vec<Inline>,
    },
    Image {
        url: String,
        alt: String,
    },
    SoftBreak,
    HardBreak,
    Custom(MarkdownNode),
}

/// Alignment for a GFM table column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TableAlign {
    #[default]
    Left,
    Center,
    Right,
}

/// One list item in an ordered or unordered list.
#[derive(Debug, Clone)]
pub struct ListItemBlock {
    pub checked: Option<bool>,
    pub blocks: Vec<Block>,
}

/// Block-level Markdown IR node.
#[derive(Debug, Clone)]
pub enum Block {
    Heading {
        level: u8,
        inlines: Vec<Inline>,
    },
    Paragraph(Vec<Inline>),
    CodeBlock {
        lang: Option<String>,
        code: String,
    },
    Blockquote(Vec<Block>),
    List {
        ordered: bool,
        start: Option<u32>,
        items: Vec<ListItemBlock>,
    },
    ThematicBreak,
    Table {
        alignments: Vec<TableAlign>,
        header: Vec<Vec<Inline>>,
        rows: Vec<Vec<Vec<Inline>>>,
    },
}

/// Parses GFM Markdown source into block IR, running `plugins` in registration order.
pub fn parse_markdown(source: &str, plugins: &[Rc<dyn MarkdownPlugin>]) -> Vec<Block> {
    if source.is_empty() {
        return Vec::new();
    }
    let ctx = MarkdownParseContext::new(source);
    let Ok(root) = markdown::to_mdast(source, &ParseOptions::gfm()) else {
        return vec![Block::Paragraph(vec![Inline::Text {
            text: source.to_owned(),
            style: InlineStyle::default(),
        }])];
    };
    let mut blocks = Vec::new();
    if let Node::Root(root) = root {
        for child in &root.children {
            lower_block(child, &ctx, plugins, &mut blocks);
        }
    }
    blocks
}

fn try_plugins(
    node: &Node,
    ctx: &MarkdownParseContext<'_>,
    plugins: &[Rc<dyn MarkdownPlugin>],
) -> Option<MarkdownNode> {
    for plugin in plugins {
        if let Some(custom) = plugin.parse(node, ctx) {
            return Some(custom);
        }
    }
    None
}

fn lower_block(
    node: &Node,
    ctx: &MarkdownParseContext<'_>,
    plugins: &[Rc<dyn MarkdownPlugin>],
    out: &mut Vec<Block>,
) {
    if let Some(custom) = try_plugins(node, ctx, plugins) {
        out.push(Block::Paragraph(vec![Inline::Custom(custom)]));
        return;
    }
    match node {
        Node::Heading(h) => {
            let mut inlines = Vec::new();
            for child in &h.children {
                lower_inline(child, InlineStyle::default(), ctx, plugins, &mut inlines);
            }
            out.push(Block::Heading {
                level: h.depth.clamp(1, 6),
                inlines,
            });
        }
        Node::Paragraph(p) => {
            let mut inlines = Vec::new();
            for child in &p.children {
                lower_inline(child, InlineStyle::default(), ctx, plugins, &mut inlines);
            }
            if !inlines.is_empty() {
                out.push(Block::Paragraph(inlines));
            }
        }
        Node::Code(code) => {
            out.push(Block::CodeBlock {
                lang: code.lang.clone().filter(|l| !l.trim().is_empty()),
                code: code.value.clone(),
            });
        }
        Node::Blockquote(quote) => {
            let mut inner = Vec::new();
            for child in &quote.children {
                lower_block(child, ctx, plugins, &mut inner);
            }
            if !inner.is_empty() {
                out.push(Block::Blockquote(inner));
            }
        }
        Node::List(list) => {
            let mut items = Vec::with_capacity(list.children.len());
            for child in &list.children {
                if let Node::ListItem(item) = child {
                    let mut item_blocks = Vec::new();
                    for sub in &item.children {
                        lower_block(sub, ctx, plugins, &mut item_blocks);
                    }
                    items.push(ListItemBlock {
                        checked: item.checked,
                        blocks: item_blocks,
                    });
                }
            }
            if !items.is_empty() {
                out.push(Block::List {
                    ordered: list.ordered,
                    start: list.start,
                    items,
                });
            }
        }
        Node::ThematicBreak(_) => {
            out.push(Block::ThematicBreak);
        }
        Node::Table(table) => {
            let alignments: Vec<TableAlign> = table
                .align
                .iter()
                .map(|a| match a {
                    AlignKind::Center => TableAlign::Center,
                    AlignKind::Right => TableAlign::Right,
                    AlignKind::Left | AlignKind::None => TableAlign::Left,
                })
                .collect();
            let mut row_iter = table.children.iter();
            let header = row_iter
                .next()
                .map(|row| lower_table_row(row, ctx, plugins))
                .unwrap_or_default();
            let rows = row_iter
                .map(|row| lower_table_row(row, ctx, plugins))
                .collect();
            out.push(Block::Table {
                alignments,
                header,
                rows,
            });
        }
        Node::Html(html) => {
            if !html.value.trim().is_empty() {
                out.push(Block::Paragraph(vec![Inline::Text {
                    text: html.value.clone(),
                    style: InlineStyle::default(),
                }]));
            }
        }
        Node::Definition(_) | Node::FootnoteDefinition(_) => {}
        other => {
            let mut inlines = Vec::new();
            lower_inline(other, InlineStyle::default(), ctx, plugins, &mut inlines);
            if !inlines.is_empty() {
                out.push(Block::Paragraph(inlines));
            }
        }
    }
}

fn lower_table_row(
    node: &Node,
    ctx: &MarkdownParseContext<'_>,
    plugins: &[Rc<dyn MarkdownPlugin>],
) -> Vec<Vec<Inline>> {
    let Node::TableRow(row) = node else {
        return Vec::new();
    };
    row.children
        .iter()
        .map(|cell| {
            let mut inlines = Vec::new();
            if let Node::TableCell(cell) = cell {
                for child in &cell.children {
                    lower_inline(child, InlineStyle::default(), ctx, plugins, &mut inlines);
                }
            }
            inlines
        })
        .collect()
}

fn lower_inline(
    node: &Node,
    style: InlineStyle,
    ctx: &MarkdownParseContext<'_>,
    plugins: &[Rc<dyn MarkdownPlugin>],
    out: &mut Vec<Inline>,
) {
    if let Some(custom) = try_plugins(node, ctx, plugins) {
        out.push(Inline::Custom(custom));
        return;
    }
    match node {
        Node::Text(t) => {
            if !t.value.is_empty() {
                out.push(Inline::Text {
                    text: t.value.clone(),
                    style,
                });
            }
        }
        Node::Strong(s) => {
            let next = InlineStyle {
                bold: true,
                ..style
            };
            for child in &s.children {
                lower_inline(child, next, ctx, plugins, out);
            }
        }
        Node::Emphasis(e) => {
            let next = InlineStyle {
                italic: true,
                ..style
            };
            for child in &e.children {
                lower_inline(child, next, ctx, plugins, out);
            }
        }
        Node::Delete(d) => {
            let next = InlineStyle {
                strikethrough: true,
                ..style
            };
            for child in &d.children {
                lower_inline(child, next, ctx, plugins, out);
            }
        }
        Node::InlineCode(c) => {
            out.push(Inline::Code(c.value.clone()));
        }
        Node::Link(link) => {
            let mut children = Vec::new();
            for child in &link.children {
                lower_inline(child, style, ctx, plugins, &mut children);
            }
            if children.is_empty() && !link.url.is_empty() {
                children.push(Inline::Text {
                    text: link.url.clone(),
                    style,
                });
            }
            out.push(Inline::Link {
                url: link.url.clone(),
                title: link.title.clone(),
                children,
            });
        }
        Node::Image(img) => {
            out.push(Inline::Image {
                url: img.url.clone(),
                alt: img.alt.clone(),
            });
        }
        Node::Break(_) => {
            out.push(Inline::HardBreak);
        }
        Node::Html(h) => {
            if !h.value.is_empty() {
                out.push(Inline::Text {
                    text: h.value.clone(),
                    style,
                });
            }
        }
        Node::Paragraph(p) => {
            for child in &p.children {
                lower_inline(child, style, ctx, plugins, out);
            }
        }
        _ => {}
    }
}

/// Renders an inline slice as plain text (used for selection/copy and accessibility).
pub fn inlines_to_plain_text(inlines: &[Inline]) -> String {
    let mut out = String::new();
    append_inlines_plain(inlines, &mut out);
    out
}

fn append_inlines_plain(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Text { text, .. } => out.push_str(text),
            Inline::Code(code) => out.push_str(code),
            Inline::Link { children, .. } => append_inlines_plain(children, out),
            Inline::Image { alt, .. } => out.push_str(alt),
            Inline::SoftBreak => out.push(' '),
            Inline::HardBreak => out.push('\n'),
            Inline::Custom(node) => out.push_str(node.as_text()),
        }
    }
}

/// Renders an inline slice back to Markdown syntax for `SelectionFormat::Markdown`.
pub fn inlines_to_markdown(inlines: &[Inline]) -> String {
    let mut out = String::new();
    append_inlines_markdown(inlines, &mut out);
    out
}

fn append_inlines_markdown(inlines: &[Inline], out: &mut String) {
    for inline in inlines {
        match inline {
            Inline::Text { text, style } => {
                if style.strikethrough {
                    out.push_str("~~");
                }
                if style.bold {
                    out.push_str("**");
                }
                if style.italic {
                    out.push('*');
                }
                out.push_str(text);
                if style.italic {
                    out.push('*');
                }
                if style.bold {
                    out.push_str("**");
                }
                if style.strikethrough {
                    out.push_str("~~");
                }
            }
            Inline::Code(code) => {
                out.push('`');
                out.push_str(code);
                out.push('`');
            }
            Inline::Link { url, children, .. } => {
                out.push('[');
                append_inlines_markdown(children, out);
                out.push_str("](");
                out.push_str(url);
                out.push(')');
            }
            Inline::Image { url, alt } => {
                out.push_str("![");
                out.push_str(alt);
                out.push_str("](");
                out.push_str(url);
                out.push(')');
            }
            Inline::SoftBreak => out.push(' '),
            Inline::HardBreak => out.push('\n'),
            Inline::Custom(node) => out.push_str(node.as_markdown()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_emphasis_links_and_inline_code() {
        let md =
            "# Title\n\nHello **bold** *italic* ~~gone~~ `code` and [Lobby](https://lobby.test).";
        let blocks = parse_markdown(md, &[]);
        assert_eq!(blocks.len(), 2);

        match &blocks[0] {
            Block::Heading { level, inlines } => {
                assert_eq!(*level, 1);
                assert_eq!(inlines_to_plain_text(inlines), "Title");
            }
            other => panic!("expected heading, got {other:?}"),
        }

        match &blocks[1] {
            Block::Paragraph(inlines) => {
                assert_eq!(
                    inlines_to_plain_text(inlines),
                    "Hello bold italic gone code and Lobby."
                );
                assert!(inlines.iter().any(|i| matches!(
                    i,
                    Inline::Text { text, style } if text == "bold" && style.bold && !style.italic
                )));
                assert!(inlines.iter().any(|i| matches!(
                    i,
                    Inline::Text { text, style } if text == "italic" && style.italic
                )));
                assert!(inlines.iter().any(|i| matches!(
                    i,
                    Inline::Text { text, style } if text == "gone" && style.strikethrough
                )));
                assert!(
                    inlines
                        .iter()
                        .any(|i| matches!(i, Inline::Code(c) if c == "code"))
                );
                assert!(inlines.iter().any(|i| matches!(
                    i,
                    Inline::Link { url, .. } if url == "https://lobby.test"
                )));
            }
            other => panic!("expected paragraph, got {other:?}"),
        }
    }

    #[test]
    fn parses_quotes_lists_breaks_tables_and_fenced_code() {
        let md = "\
> quoted line

- first
- [x] done

1. one
2. two

---

```rust
fn main() {}
```

| A | B |
| :--- | ---: |
| 1 | 2 |
";
        let blocks = parse_markdown(md, &[]);
        assert!(matches!(blocks[0], Block::Blockquote(_)));
        assert!(matches!(
            &blocks[1],
            Block::List {
                ordered: false,
                items,
                ..
            } if items.len() == 2 && items[1].checked == Some(true)
        ));
        assert!(matches!(
            &blocks[2],
            Block::List {
                ordered: true,
                start: Some(1),
                items,
            } if items.len() == 2
        ));
        assert!(matches!(blocks[3], Block::ThematicBreak));
        assert!(matches!(
            &blocks[4],
            Block::CodeBlock {
                lang: Some(lang),
                code,
            } if lang == "rust" && code == "fn main() {}"
        ));
        assert!(matches!(
            &blocks[5],
            Block::Table { alignments, header, rows }
                if alignments == &[TableAlign::Left, TableAlign::Right]
                    && header.len() == 2
                    && rows.len() == 1
        ));
    }

    struct TagPlugin;

    impl MarkdownPlugin for TagPlugin {
        fn name(&self) -> &str {
            "test-tag"
        }

        fn parse(&self, node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
            let Node::Link(link) = node else { return None };
            let target = link.url.strip_prefix("tag:")?;
            Some(
                MarkdownNode::new("test-tag", target.to_owned())
                    .text(format!("@{target}"))
                    .markdown(format!("[{target}](tag:{target})")),
            )
        }

        fn render_inline(
            &self,
            _: &MarkdownNode,
            _: &InlineRenderContext,
            _: &mut Window,
            _: &mut App,
        ) -> Option<InlineElement> {
            None
        }
    }

    #[test]
    fn plugin_intercepts_custom_links_before_default_handling() {
        let plugins: Vec<Rc<dyn MarkdownPlugin>> = vec![Rc::new(TagPlugin)];
        let blocks = parse_markdown("Hi [alice](tag:alice)!", &plugins);
        let Block::Paragraph(inlines) = &blocks[0] else {
            panic!("expected paragraph");
        };
        assert_eq!(inlines_to_plain_text(inlines), "Hi @alice!");
        assert_eq!(inlines_to_markdown(inlines), "Hi [alice](tag:alice)!");
        let custom = inlines
            .iter()
            .find_map(|i| match i {
                Inline::Custom(node) => Some(node),
                _ => None,
            })
            .expect("plugin node emitted");
        assert_eq!(custom.plugin(), "test-tag");
        assert_eq!(custom.data::<String>().map(String::as_str), Some("alice"));
    }
}
