//! Custom layout placing a message bubble and its hover action bar on one row.

use std::panic::Location;

use gpui::{
    AlignItems, AnyElement, App, AvailableSpace, Bounds, Display, Element, ElementId,
    FlexDirection, GlobalElementId, InspectorElementId, JustifyContent, LayoutId, Pixels, Style,
    Window, point, relative, size,
};

use crate::scale::u;

/// Horizontal gap between a message bubble and its hover action bar when room allows.
const ACTIONS_GAP: f32 = 6.;

/// Places a message bubble and its hover action bar on one row. When the bar fits beside the
/// bubble inside the row width it sits `ACTIONS_GAP` away; when a wide bubble in a narrow column
/// leaves less room than the bar needs, the bar clamps flush to the row edge over the bubble so it
/// never clips off-screen and stays inside the row's hover hitbox.
pub(super) struct BubbleWithActions {
    pub(super) mine: bool,
    pub(super) bubble: AnyElement,
    pub(super) actions: Option<AnyElement>,
}

impl Element for BubbleWithActions {
    type RequestLayoutState = LayoutId;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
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
        let bubble_id = self.bubble.request_layout(window, cx);
        let style = Style {
            display: Display::Flex,
            flex_direction: FlexDirection::Row,
            align_items: Some(AlignItems::Center),
            justify_content: Some(if self.mine {
                JustifyContent::FlexEnd
            } else {
                JustifyContent::FlexStart
            }),
            size: size(relative(1.).into(), gpui::Length::Auto),
            min_size: size(Pixels::ZERO.into(), gpui::Length::Auto),
            ..Default::default()
        };
        let row_id = window.request_layout(style, [bubble_id], cx);
        (row_id, bubble_id)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        bubble_id: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        self.bubble.prepaint(window, cx);
        let bubble_bounds = window.layout_bounds(*bubble_id);
        if let Some(actions) = &mut self.actions {
            let gap = u(ACTIONS_GAP).to_pixels(window.rem_size());
            let sz = actions.layout_as_root(
                size(AvailableSpace::MaxContent, AvailableSpace::MaxContent),
                window,
                cx,
            );
            let x = if self.mine {
                (bubble_bounds.left() - gap - sz.width).max(bounds.left())
            } else {
                (bubble_bounds.right() + gap).min((bounds.right() - sz.width).max(bounds.left()))
            };
            let y = bubble_bounds.top() + (bubble_bounds.size.height - sz.height) / 2.;
            actions.prepaint_at(point(x, y), window, cx);
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _bubble_id: &mut Self::RequestLayoutState,
        _prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        self.bubble.paint(window, cx);
        if let Some(actions) = &mut self.actions {
            actions.paint(window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use gpui::{
        Context, InteractiveElement as _, IntoElement, Modifiers, MouseButton, MouseDownEvent,
        MouseMoveEvent, MouseUpEvent, ParentElement as _, PlatformInput, Render,
        StatefulInteractiveElement as _, Styled as _, TestAppContext, Window, div, px,
    };
    use lobby_protocol::MessageId;

    use crate::{
        components::{
            attachments::{Cards, Slot},
            feed::{ContentColumn, MessageChange, MessageRow, message_row::message_row},
        },
        ui::{
            self, Theme,
            test_probe::{Probe, TestWindowExt as _},
        },
    };

    #[gpui::test]
    fn clamped_hover_action_bar_stays_in_row_and_clicks_react(cx: &mut TestAppContext) {
        cx.update(|cx| {
            ui::init(cx);
            crate::appearance::apply(&lobby_client::Settings::default(), cx);
        });
        let events: Rc<RefCell<Vec<(MessageId, MessageChange)>>> =
            Rc::new(RefCell::new(Vec::new()));
        let row_hovered = Rc::new(Cell::new(false));

        struct RowHost {
            events: Rc<RefCell<Vec<(MessageId, MessageChange)>>>,
            row_hovered: Rc<Cell<bool>>,
        }

        impl Render for RowHost {
            fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
                let events = Rc::clone(&self.events);
                let row_hovered = Rc::clone(&self.row_hovered);
                let cards = Cards {
                    images: Rc::new(|_, _| Slot::Failed),
                    avatars: Rc::new(|_, _| None),
                    emotes: None,
                    max_w: 300.,
                    on_open: Rc::new(|_, _, _, _| {}),
                    on_change: Rc::new(move |id, change, _, _| {
                        events.borrow_mut().push((id, change));
                    }),
                    on_mention: None,
                };
                let row = MessageRow {
                    id: Some(MessageId::new(7).unwrap()),
                    key: "m7".into(),
                    author: "me".into(),
                    avatar: None,
                    mine: true,
                    first: true,
                    deactivated: false,
                    mentions_me: false,
                    text: "A long own message that fills the bubble max width in a narrow column"
                        .into(),
                    markdown:
                        "A long own message that fills the bubble max width in a narrow column"
                            .into(),
                    emote_only: false,
                    inline_meta: false,
                    time: "09:28".into(),
                    full_time: "09:28".into(),
                    edited: false,
                    pending: None,
                    reply_to: None,
                    attachments: Vec::new(),
                    reactions: Vec::new(),
                };
                div()
                    .id("row-host")
                    .w(px(360.)) // px: narrow test viewport for clamped hover actions
                    .bg(Theme::global(cx).background)
                    .on_hover(move |hovered, _, _| row_hovered.set(*hovered))
                    .child(message_row(
                        &row,
                        true,
                        false,
                        ContentColumn::in_page(360.),
                        |_, _| {},
                        &cards,
                        cx,
                    ))
            }
        }

        let (_view, mut visual, probe) = Probe::render(cx, {
            let events = Rc::clone(&events);
            let row_hovered = Rc::clone(&row_hovered);
            move |_, _| RowHost {
                events,
                row_hovered,
            }
        });

        let row_bounds = probe.snapshot("row-m7").unwrap().bounds();
        // Hover the message bubble first, then move onto quick-react-m7-0 (👍) and click it.
        let bubble_pt = probe.snapshot("message-text-m7").unwrap().bounds().center();
        visual.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: bubble_pt,
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }),
                cx,
            );
            window.render_frame(cx);
        });
        assert!(row_hovered.get(), "hovering the bubble must hover the row");
        let probe = Probe::capture(&mut visual);
        let react_bounds = probe.snapshot("quick-react-m7-0").unwrap().bounds();
        assert!(
            react_bounds.left() >= row_bounds.left()
                && react_bounds.right() <= row_bounds.right()
                && react_bounds.top() >= row_bounds.top()
                && react_bounds.bottom() <= row_bounds.bottom(),
            "hover action bar must stay inside row bounds: react={react_bounds:?} row={row_bounds:?}"
        );

        let react_pt = react_bounds.center();
        visual.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: react_pt,
                    pressed_button: None,
                    modifiers: Modifiers::default(),
                }),
                cx,
            );
            window.render_frame(cx);
        });
        assert!(
            row_hovered.get(),
            "moving onto the hover action bar must keep the row hovered"
        );
        visual.update(|window, cx| {
            window.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    button: MouseButton::Left,
                    position: react_pt,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            window.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    button: MouseButton::Left,
                    position: react_pt,
                    modifiers: Modifiers::default(),
                    click_count: 1,
                }),
                cx,
            );
            window.render_frame(cx);
        });
        assert_eq!(
            *events.borrow(),
            vec![(
                MessageId::new(7).unwrap(),
                MessageChange::React {
                    emoji: "👍".into(),
                    active: true,
                }
            )]
        );
    }
}
