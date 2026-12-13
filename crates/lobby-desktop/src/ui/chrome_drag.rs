use gpui::{
    App, Div, InteractiveElement as _, IntoElement, MouseButton, MouseMoveEvent, RenderOnce, Window,
};

#[derive(IntoElement)]
pub(crate) struct ChromeDrag {
    id: &'static str,
    area: Div,
}

impl ChromeDrag {
    pub(crate) fn new(id: &'static str, area: Div) -> Self {
        Self { id, area }
    }
}

impl RenderOnce for ChromeDrag {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        // Mouse listeners survive `AnyView::cached` replays, whereas `WindowControlArea::Drag`
        // hitboxes are dropped by GPUI's `reuse_paint` on Windows.
        let armed = window.use_keyed_state(self.id, cx, |_, _| false);
        self.area
            .id(self.id)
            .on_mouse_down_out(window.listener_for(&armed, |armed, _, _, _| *armed = false))
            .on_mouse_down(
                MouseButton::Left,
                window.listener_for(&armed, |armed, _, _, _| *armed = true),
            )
            .on_mouse_up(
                MouseButton::Left,
                window.listener_for(&armed, |armed, _, _, _| *armed = false),
            )
            .on_mouse_move(
                window.listener_for(&armed, |armed, ev: &MouseMoveEvent, window, cx| {
                    if std::mem::take(armed)
                        && ev.pressed_button == Some(MouseButton::Left)
                        && !cx.has_active_drag()
                    {
                        crate::host::start_window_move(window);
                    }
                }),
            )
    }
}
