//! Inline room for the time at the end of a Message's last paragraph.

use gpui::{
    AnyElement, App, Div, Hsla, InteractiveElement as _, IntoElement as _, ParentElement as _,
    SharedString, StatefulInteractiveElement as _, Styled as _, Window, div,
    prelude::FluentBuilder as _, relative,
};
use lobby_client::copy;

use super::MessageRow;
use crate::{
    components::{BODY_LINE_HEIGHT, ICON_XS},
    scale::u,
    ui::{
        self, TestSupportExt as _,
        markdown::{
            InlineElement, InlineRenderContext, MarkdownNode, MarkdownParseContext, MarkdownPlugin,
            markdown_ast::Node,
        },
    },
};

pub(crate) const MARKER: &str = "[](lobby-meta:)";

pub(super) struct MetaRoom {
    key: SharedString,
    time: SharedString,
    full_time: SharedString,
    edited: bool,
    mine: bool,
}

impl MetaRoom {
    pub(super) fn of(message: &MessageRow) -> Self {
        Self {
            key: message.key.clone(),
            time: message.time.clone(),
            full_time: message.full_time.clone(),
            edited: message.edited,
            mine: message.mine,
        }
    }

    pub(super) fn shape(&self, muted: Hsla, delivery: Option<AnyElement>, visible: bool) -> Div {
        let full = self.full_time.clone();
        let time = div().child(self.time.clone());
        let edited = div().flex_shrink_0().child(copy::EDITED);
        let (time, edited) = if visible {
            (
                time.id(SharedString::from(format!("{}-time", self.key)))
                    .tooltip(move |_, cx| ui::tooltip(full.clone(), cx))
                    .test_support()
                    .into_any_element(),
                edited
                    .id(SharedString::from(format!("{}-edited", self.key)))
                    .test_support()
                    .into_any_element(),
            )
        } else {
            (time.into_any_element(), edited.into_any_element())
        };
        div()
            .flex()
            .flex_shrink_0()
            .items_end()
            .self_end()
            .h(u(BODY_LINE_HEIGHT))
            .pb(u(2.))
            .gap_1()
            .text_size(u(11.))
            .line_height(relative(1.25))
            .text_color(muted)
            .when(self.edited, |d| d.child(edited))
            .child(time)
            // Confirmation leaves the delivery slot in place so wrapping stays the same.
            .when(self.mine, |d| {
                d.child(div().flex().w(u(ICON_XS)).children(delivery))
            })
    }
}

impl MarkdownPlugin for MetaRoom {
    fn name(&self) -> &str {
        "lobby-meta"
    }

    fn parse(&self, node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Link(link) = node else { return None };
        (link.url == "lobby-meta:" && link.children.is_empty())
            .then(|| MarkdownNode::new("lobby-meta", ()).text(" ").markdown(" "))
    }

    fn render_inline(
        &self,
        _: &MarkdownNode,
        _: &InlineRenderContext,
        _: &mut Window,
        _: &mut App,
    ) -> Option<InlineElement> {
        Some(InlineElement::new(
            div()
                .pl(u(8.))
                .child(self.shape(Hsla::default(), None, false))
                .invisible(),
        ))
    }
}
