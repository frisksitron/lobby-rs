//! Single-line in-Lobby message filter bar, toggled with `Ctrl+F`. Filtering happens right inside
//! the main chat feed so full matching Messages are shown with matched terms highlighted.

use std::{rc::Rc, time::Duration};

use gpui_kit::{
    App, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, KeyDownEvent,
    ParentElement as _, Render, SharedString, Styled as _, Subscription, Task, TestSupportExt as _,
    Window,
    assets::IconName,
    base::input::{InputEvent, InputState},
    div,
    prelude::FluentBuilder as _,
};
use lobby_client::Intent;

use crate::kit::ActiveTheme as _;
use crate::scale::{CONTROL_RADIUS, u};
use crate::session_entity::SessionEntity;
use crate::ui::{self, Icon};

const SEARCH_DEBOUNCE: Duration = Duration::from_millis(200);

pub type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct SearchBar {
    session: Entity<SessionEntity>,
    input: Entity<InputState>,
    open: bool,
    debounce: Option<Task<()>>,
    on_close: OnClose,
    _subscriptions: Vec<Subscription>,
}

impl SearchBar {
    pub fn new(
        session: Entity<SessionEntity>,
        on_close: OnClose,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search messages..."));
        let sub_input =
            cx.subscribe_in(&input, window, |this, _, ev: &InputEvent, _, cx| match ev {
                InputEvent::Change => this.on_change(cx),
                InputEvent::PressEnter { .. } => this.submit_now(cx),
                _ => {}
            });
        let search_topic = session.read(cx).search_topic();
        let sub_session = cx.observe(&search_topic, |this, _, cx| {
            if this.open {
                cx.notify();
            }
        });
        Self {
            session,
            input,
            open: false,
            debounce: None,
            on_close,
            _subscriptions: vec![sub_input, sub_session],
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open = true;
        self.input.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    /// Closes the bar without invoking `on_close`; used by callers that already hold `LobbyView`.
    pub fn close_from_parent(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        self.debounce = None;
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
        self.session
            .update(cx, |s, cx| s.dispatch(Intent::ClearSearch, cx));
        cx.notify();
    }

    pub fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.close_from_parent(window, cx);
        (self.on_close)(window, cx);
    }

    fn on_change(&mut self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        let text = self.input.read(cx).value().to_string();
        if text.trim().is_empty() {
            self.debounce = None;
            self.session
                .update(cx, |s, cx| s.dispatch(Intent::ClearSearch, cx));
            cx.notify();
            return;
        }
        let timer = cx.background_executor().timer(SEARCH_DEBOUNCE);
        self.debounce = Some(cx.spawn(async move |this, cx| {
            timer.await;
            let _ = this.update(cx, |this, cx| {
                this.submit_now(cx);
            });
        }));
    }

    fn submit_now(&mut self, cx: &mut Context<Self>) {
        self.debounce = None;
        let text = self.input.read(cx).value().to_string();
        if text.trim().is_empty() {
            self.session
                .update(cx, |s, cx| s.dispatch(Intent::ClearSearch, cx));
        } else {
            self.session
                .update(cx, |s, cx| s.dispatch(Intent::Search(text), cx));
        }
        cx.notify();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() {
            cx.stop_propagation();
            self.close(window, cx);
        }
    }
}

impl Render for SearchBar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let search = self
            .session
            .read(cx)
            .state()
            .map(|s| s.search.clone())
            .unwrap_or_default();
        let (muted, border, card_bg) = {
            let theme = cx.theme();
            (
                theme.muted_foreground,
                theme.border,
                theme.secondary.opacity(0.45),
            )
        };

        let status = if search.loading {
            Some(SharedString::from("Searching..."))
        } else if !search.query.is_empty() && search.error.is_none() {
            let n = search.results.len();
            let plus = if search.has_more { "+" } else { "" };
            let word = if n == 1 && plus.is_empty() {
                "match"
            } else {
                "matches"
            };
            Some(SharedString::from(format!("{n}{plus} {word}")))
        } else {
            None
        };

        div()
            .id("search-bar")
            .debug_selector(|| "search-bar".into())
            .on_key_down(cx.listener(Self::on_key_down))
            .flex()
            .items_center()
            .gap(u(6.))
            .px(u(8.))
            .py(u(4.))
            .min_w_0()
            .rounded(u(CONTROL_RADIUS))
            .border_1()
            .border_color(border)
            .bg(card_bg)
            .child(Icon::new(IconName::Search).size(u(14.)).text_color(muted))
            .child(
                div().flex_1().min_w_0().child(
                    ui::Field::new(&self.input)
                        .id("search-input")
                        .size(ui::Size::Bar)
                        .appearance(false)
                        .focus_ring(false),
                ),
            )
            .when_some(status, |row, text| {
                row.child(div().flex_none().text_xs().text_color(muted).child(text))
            })
            .child(
                ui::Button::new("search-close")
                    .debug_selector(|| "search-close".into())
                    .size(ui::Size::Bar)
                    .icon(IconName::X)
                    .accessibility_label("Close search")
                    .tooltip("Close search (Esc)")
                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx))),
            )
            .test_support()
            .into_any_element()
    }
}
