use gpui_kit::{App, Div, IntoElement, RenderOnce, Window};

#[cfg(not(target_os = "windows"))]
use gpui_kit::{InteractiveElement as _, MouseButton};
#[cfg(target_os = "windows")]
use gpui_kit::{InteractiveElement as _, WindowControlArea};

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
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let area = self.area.id(self.id);
        #[cfg(target_os = "windows")]
        return area.window_control_area(WindowControlArea::Drag);

        #[cfg(not(target_os = "windows"))]
        {
            let armed = _window.use_keyed_state(self.id, _cx, |_, _| false);
            area.on_mouse_down_out(_window.listener_for(&armed, |armed, _, _, _| *armed = false))
                .on_mouse_down(
                    MouseButton::Left,
                    _window.listener_for(&armed, |armed, _, _, _| *armed = true),
                )
                .on_mouse_up(
                    MouseButton::Left,
                    _window.listener_for(&armed, |armed, _, _, _| *armed = false),
                )
                .on_mouse_move(_window.listener_for(&armed, |armed, _, window, _| {
                    if std::mem::take(armed) {
                        window.start_window_move();
                    }
                }))
        }
    }
}
