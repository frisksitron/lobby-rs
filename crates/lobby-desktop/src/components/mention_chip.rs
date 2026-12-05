//! `lobby_client::message_text` writes a mention as a link whose URL has the [`MENTION_SCHEME`].
//! This plugin takes that link before the Markdown view makes it clickable.

use std::sync::Arc;

use gpui_kit::{
    App, BorderStyle, Bounds, ContentMask, Edges, Entity, FontWeight, Hsla,
    InteractiveElement as _, MouseButton, ParentElement as _, Pixels, Point, Styled as _, Window,
    base::{
        InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
        input::TextareaState, markdown_ast::Node,
    },
    div, point,
    prelude::FluentBuilder as _,
    quad, size,
};
use lobby_client::{
    compose::mention_spans,
    message_text::{MENTION_SCHEME, MentionNames},
};

use crate::kit::ActiveTheme as _;
use crate::scale::u;
use crate::ui::contrast::{MENTION_FILL_OPACITY, colours};

const NAME: &str = "lobby-mention";
/// The chip's air to the sides of its words.
const PAD_X: f32 = 4.;
/// How much shorter the chip is than the line, so chips on two lines do not touch.
const LINE_INSET: f32 = 3.;
/// The chip's corner radius.
const RADIUS: f32 = crate::ui::nested_radius(crate::scale::CONTROL_RADIUS, PAD_X);

/// The chip's fill, behind its words.
pub(crate) fn fill(cx: &App) -> Hsla {
    cx.theme().primary.opacity(MENTION_FILL_OPACITY)
}

/// A chip's fill behind each mention in the composer's field, painted over its text. Call it in
/// the paint of a canvas laid over the field and after it, so the field's layout is this frame's.
/// The text cannot change colour, so this is only the fill. `names` are the Members now; a
/// mention is what [`mention_spans`] says, the same as in the sent Message.
pub(crate) fn paint_in_field(
    field: &Bounds<Pixels>,
    input: &Entity<TextareaState>,
    names: &MentionNames,
    window: &mut Window,
    cx: &mut App,
) {
    let state = input.read(cx);
    let spans = mention_spans(&state.value(), names);
    if spans.is_empty() {
        return;
    }
    let color = fill(cx);
    let rem = window.rem_size();
    let inset = u(LINE_INSET).to_pixels(rem);
    let pad = u(PAD_X).to_pixels(rem);
    let radius = crate::scale::device_in(RADIUS, cx);
    window.with_content_mask(Some(ContentMask { bounds: *field }), |window| {
        for span in spans {
            // A span that wraps or is off screen has no one row to fill.
            let (Some(row), Some(all)) = (
                state.range_to_bounds(&(span.start..span.start)),
                state.range_to_bounds(&span),
            ) else {
                continue;
            };
            let taller = f32::from(all.size.height - row.size.height).abs() > 0.5;
            if taller || f32::from(all.size.width) <= 0. {
                continue;
            }
            let chip = Bounds::new(
                point(all.origin.x - pad, all.origin.y + inset / 2.),
                size(all.size.width + pad * 2., all.size.height - inset),
            );
            window.paint_quad(quad(
                chip,
                radius,
                color,
                Edges::default(),
                color,
                BorderStyle::default(),
            ));
        }
    });
}

/// Invoked when a member mention chip in chat is clicked, with the lowercase username and
/// click position.
pub type OnMention = Arc<dyn Fn(&str, Point<Pixels>, &mut Window, &mut App) + Send + Sync>;

pub struct MentionChip {
    mine: bool,
    on_mention: Option<OnMention>,
}

impl MentionChip {
    pub(super) fn new(mine: bool, on_mention: Option<OnMention>) -> Self {
        Self { mine, on_mention }
    }
}

impl MarkdownPlugin for MentionChip {
    fn name(&self) -> &str {
        NAME
    }

    fn parse(&self, node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Link(link) = node else { return None };
        let target = link.url.strip_prefix(MENTION_SCHEME)?;
        let words: String = link
            .children
            .iter()
            .filter_map(|c| match c {
                Node::Text(t) => Some(t.value.as_str()),
                _ => None,
            })
            .collect();
        Some(MarkdownNode::new(NAME, target.to_owned()).text(words))
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let (ink, chip) = if self.mine {
            (
                colours(cx).own_mention,
                Some(gpui_kit::white().opacity(MENTION_FILL_OPACITY)),
            )
        } else {
            (cx.theme().link, None)
        };
        let target = node
            .data::<String>()
            .filter(|t| t.as_str() != lobby_protocol::EVERYONE)
            .cloned();
        let clickable = target.zip(self.on_mention.clone());
        let hover_bg = if self.mine {
            gpui_kit::white().opacity(MENTION_FILL_OPACITY + 0.08)
        } else {
            cx.theme().primary.opacity(0.12)
        };
        Some(InlineElement::new(
            div()
                .relative()
                .flex()
                .items_center()
                .h(context.line_height())
                .when_some(chip, |d, fill| {
                    d.px(u(PAD_X)).child(
                        div()
                            .absolute()
                            .inset_0()
                            .top(u(LINE_INSET / 2.))
                            .bottom(u(LINE_INSET / 2.))
                            .rounded(u(RADIUS))
                            .bg(fill),
                    )
                })
                .when_some(clickable, |d, (target, on_mention)| {
                    let selector = target.clone();
                    d.debug_selector(move || format!("mention-{selector}"))
                        .rounded(u(RADIUS))
                        .cursor_pointer()
                        .hover(move |s| s.bg(hover_bg))
                        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                            cx.stop_propagation();
                            on_mention(&target, ev.position, window, cx);
                        })
                })
                .text_color(ink)
                .text_size(context.font_size())
                .line_height(context.line_height())
                .font_weight(FontWeight::SEMIBOLD)
                .child(node.as_text().to_owned()),
        ))
    }
}
