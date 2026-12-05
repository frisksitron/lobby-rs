//! `lobby_client::message_text` writes a `:name:` emote as a link whose URL starts with
//! [`EMOTE_SCHEME`]. This plugin intercepts it and renders the live 7TV emote inline in chat.

use std::sync::atomic::{AtomicUsize, Ordering};

use gpui_kit::{
    App, InteractiveElement as _, ParentElement as _, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window,
    base::{
        InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
        markdown_ast::Node,
    },
    div,
};
use lobby_client::message_text::EMOTE_SCHEME;
use lobby_protocol::SevenTvId;

use super::emote_images::{EmotePictureOf, EmoteSlot, emote_box, synced_emote_img};
use crate::kit::ActiveTheme as _;
use crate::scale::u;
use crate::ui;

const NAME: &str = "lobby-emote";
const INLINE_HEIGHT: f32 = 24.;
const JUMBO_HEIGHT: f32 = 38.;
const PAD_X: f32 = 3.;
const RADIUS: f32 = ui::nested_radius(crate::scale::CONTROL_RADIUS, PAD_X);

#[derive(Clone)]
struct EmoteData {
    id: SevenTvId,
    label: SharedString,
    width: u16,
    height: u16,
}

/// Parses `lobby-emote:<id>?w=<w>&h=<h>` into an [`EmoteData`].
fn parse_emote_url(url: &str, label: SharedString) -> Option<EmoteData> {
    let rest = url.strip_prefix(EMOTE_SCHEME)?;
    let (id_part, query) = rest.split_once('?').unwrap_or((rest, ""));
    let id = SevenTvId::parse(id_part).ok()?;
    let (mut width, mut height) = (64u16, 64u16);
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            match k {
                "w" => {
                    if let Ok(w) = v.parse::<u16>() {
                        width = w.max(1);
                    }
                }
                "h" => {
                    if let Ok(h) = v.parse::<u16>() {
                        height = h.max(1);
                    }
                }
                _ => {}
            }
        }
    }
    Some(EmoteData {
        id,
        label,
        width,
        height,
    })
}

pub struct EmoteChip {
    msg_key: SharedString,
    jumbo: bool,
    emotes: Option<EmotePictureOf>,
    seq: AtomicUsize,
}

impl EmoteChip {
    pub(super) fn new(msg_key: SharedString, jumbo: bool, emotes: Option<EmotePictureOf>) -> Self {
        Self {
            msg_key,
            jumbo,
            emotes,
            seq: AtomicUsize::new(0),
        }
    }
}

impl MarkdownPlugin for EmoteChip {
    fn name(&self) -> &str {
        NAME
    }

    fn parse(&self, node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Link(link) = node else { return None };
        let words: String = link
            .children
            .iter()
            .filter_map(|c| match c {
                Node::Text(t) => Some(t.value.as_str()),
                _ => None,
            })
            .collect();
        let data = parse_emote_url(&link.url, SharedString::from(words.clone()))?;
        Some(MarkdownNode::new(NAME, data).text(words))
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        context: &InlineRenderContext,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<InlineElement> {
        let data = node.data::<EmoteData>()?;
        let target_h = if self.jumbo {
            JUMBO_HEIGHT
        } else {
            INLINE_HEIGHT
        };
        let (w, h) = emote_box(data.width, data.height, target_h);
        let label = data.label.clone();
        let seq = self.seq.fetch_add(1, Ordering::Relaxed);
        let id = (self.msg_key.clone(), seq);
        let slot = self.emotes.as_ref().map(|load| load(&data.id, cx));
        let inner = match slot {
            Some(EmoteSlot::Ready(texture)) => div()
                .flex()
                .items_center()
                .justify_center()
                .w(u(w))
                .h(u(h))
                .mx(u(1.))
                .child(synced_emote_img(texture))
                .id(id)
                .tooltip(move |_, cx| ui::tooltip(label.clone(), cx)),
            Some(EmoteSlot::Loading) => div()
                .w(u(w))
                .h(u(h))
                .mx(u(1.))
                .rounded(u(RADIUS))
                .bg(cx.theme().secondary.opacity(0.45))
                .id(id)
                .tooltip(move |_, cx| ui::tooltip(label.clone(), cx)),
            Some(EmoteSlot::Failed) | None => div()
                .id(id)
                .text_size(context.font_size())
                .line_height(context.line_height())
                .child(label),
        };
        Some(InlineElement::new(inner))
    }
}
