//! Visual style configuration for [super::MarkdownView].

use std::rc::Rc;

use gpui::{App, HighlightStyle, Hsla, Rems, StyleRefinement, Styled as _, rems};

use super::{CODE_BLOCK_PAD_X, HeadingStyleFn};
use crate::scale::{CONTROL_RADIUS, u};
use crate::ui::theme::{ActiveTheme as _, Theme};

const CODE_BLOCK_PAD_Y: f32 = 6.;
const CODE_BLOCK_RADIUS: f32 = CONTROL_RADIUS;
const INLINE_CODE_PAD: f32 = 4.;
pub(super) const INLINE_CODE_RADIUS: f32 =
    crate::ui::nested_radius(CONTROL_RADIUS, INLINE_CODE_PAD);
pub(super) const QUOTE_BAR_W: f32 = 3.;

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
        Self::from_theme_ref(cx.theme())
    }

    pub(super) fn from_theme_ref(theme: &Theme) -> Self {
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
