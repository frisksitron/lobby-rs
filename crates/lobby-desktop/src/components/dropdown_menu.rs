//! Dropdown menus that open and close with Lobby's [`Reveal`] motion. Built on `base::Popover` and
//! the kit's `PopupMenu` so keyboard navigation, Escape and focus return stay identical while the
//! panel shares the same 150 ms / 100 ms rhythm as the rest of Lobby's popovers.

use std::{cell::Cell, rc::Rc};

use gpui_kit::{
    Anchor, App, Context, DismissEvent, ElementId, Entity, Focusable as _, IntoElement,
    ParentElement as _, Point, RenderOnce, Styled as _, Subscription, Window,
    base::{ElementExt as _, POPUP_PRIORITY, Popover, Positioner, Selectable},
    deferred, div,
};

use crate::{
    kit::menu::PopupMenu,
    scale::u,
    ui::motion::{Reveal, Side},
};

const MENU_OFFSET: f32 = 4.;

type MenuBuilder = Rc<dyn Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu>;
type OpenChangeHandler = Rc<dyn Fn(&bool, &mut Window, &mut App)>;

#[derive(Default)]
struct DropdownState {
    open: bool,
    active: Option<Entity<PopupMenu>>,
    /// Kept while closing so the fade-out draws the same menu where it last stood.
    drawn: Option<Entity<PopupMenu>>,
    dismiss: Option<Subscription>,
}

/// A trigger paired with a kit `PopupMenu` that reveals in and fades out on [`Reveal`].
#[derive(IntoElement)]
pub struct RevealMenu<T: Selectable + IntoElement + 'static> {
    id: ElementId,
    anchor: Anchor,
    offset: f32,
    trigger: T,
    builder: MenuBuilder,
    on_open_change: Option<OpenChangeHandler>,
}

impl<T: Selectable + IntoElement + 'static> RevealMenu<T> {
    pub fn new(
        id: impl Into<ElementId>,
        anchor: impl Into<Anchor>,
        trigger: T,
        builder: impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static,
    ) -> Self {
        Self {
            id: id.into(),
            anchor: anchor.into(),
            offset: MENU_OFFSET,
            trigger,
            builder: Rc::new(builder),
            on_open_change: None,
        }
    }

    pub fn offset(mut self, offset: f32) -> Self {
        self.offset = offset;
        self
    }

    pub fn on_open_change(
        mut self,
        callback: impl Fn(&bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open_change = Some(Rc::new(callback));
        self
    }
}

fn reveal_side(anchor: Anchor) -> Side {
    match anchor {
        Anchor::BottomLeft | Anchor::BottomCenter | Anchor::BottomRight => Side::Bottom,
        Anchor::LeftCenter => Side::Left,
        Anchor::RightCenter => Side::Right,
        Anchor::TopLeft | Anchor::TopCenter | Anchor::TopRight => Side::Top,
    }
}

impl<T: Selectable + IntoElement + 'static> RenderOnce for RevealMenu<T> {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| DropdownState::default());
        let open = state.read(cx).open;
        let reveal = Reveal::new((self.id.clone(), "reveal"), open, window, cx);
        if !reveal.is_drawn() && state.read(cx).drawn.is_some() {
            state.update(cx, |s, _| s.drawn = None);
        }
        let stood = window
            .use_keyed_state((self.id.clone(), "stood"), cx, |_, _| {
                Rc::new(Cell::new(Point::default()))
            })
            .read(cx)
            .clone();
        let side = reveal_side(self.anchor);
        let leaving = reveal
            .is_closing()
            .then(|| state.read(cx).drawn.clone())
            .flatten()
            .map(|menu| {
                let surface = reveal.apply(div().child(menu), side);
                deferred(Positioner::corner(Anchor::TopLeft, stood.get()).child(surface))
                    .with_priority(POPUP_PRIORITY)
                    .beyond_window()
            });

        let state_change = state.clone();
        let on_open_change = self.on_open_change;
        let state_content = state.clone();
        let builder = self.builder;
        let parent_view_id = window.current_view();

        let popover = Popover::new((self.id, "popover"))
            .anchor(self.anchor)
            .offset(u(self.offset).to_pixels(window.rem_size()))
            .overlay_closable(false)
            .trigger(self.trigger)
            .on_open_change(move |open, window, cx| {
                state_change.update(cx, |s, _| {
                    s.open = *open;
                    if !*open {
                        s.active = None;
                        s.dismiss = None;
                    }
                });
                if let Some(cb) = &on_open_change {
                    cb(open, window, cx);
                }
            })
            .content(move |_, window, cx| {
                let menu = match state_content.read(cx).active.clone() {
                    Some(menu) => menu,
                    None => {
                        let builder = builder.clone();
                        let menu = PopupMenu::build(window, cx, move |menu, window, cx| {
                            builder(menu, window, cx)
                        });
                        menu.focus_handle(cx).focus(window, cx);
                        let popover_state = cx.entity().downgrade();
                        let state_weak = state_content.downgrade();
                        let sub =
                            window.subscribe(&menu, cx, move |_, _: &DismissEvent, window, cx| {
                                _ = state_weak.update(cx, |s, _| {
                                    s.open = false;
                                    s.active = None;
                                    s.dismiss = None;
                                });
                                if let Some(popover_state) = popover_state.upgrade() {
                                    popover_state.update(cx, |s, cx| s.dismiss(window, cx));
                                }
                                cx.notify(parent_view_id);
                                window.refresh();
                            });
                        state_content.update(cx, |s, _| {
                            s.active = Some(menu.clone());
                            s.drawn = Some(menu.clone());
                            s.dismiss = Some(sub);
                        });
                        menu
                    }
                };
                let stood = stood.clone();
                let surface = div()
                    .on_prepaint(move |bounds, window, _| {
                        stood.set(bounds.origin - reveal.offset(side, window));
                    })
                    .child(menu);
                reveal.apply(surface, side)
            });

        div()
            .min_w_0()
            .max_w_full()
            .child(popover)
            .children(leaving)
    }
}
