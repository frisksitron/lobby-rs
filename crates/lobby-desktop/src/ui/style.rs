//! Style refinement helpers, flex constructors, and element extension traits directly on `gpui`.

use gpui::{
    App, Bounds, Div, Global, InteractiveElement, MouseButton, MouseDownEvent, ParentElement,
    Pixels, Refineable as _, StyleRefinement, Styled, Window, canvas, div,
};

/// Applies `own` as base defaults underneath `el`'s existing style overrides so any style property
/// the caller set on `el` always wins, regardless of fluent chain order.
pub fn under<E: Styled>(mut el: E, mut own: StyleRefinement) -> E {
    let caller = std::mem::take(el.style());
    own.refine(&caller);
    *el.style() = own;
    el
}

/// Applies `overrides` on top of `target`.
pub fn refine_style(target: &mut StyleRefinement, overrides: &StyleRefinement) {
    target.refine(overrides);
}

/// Horizontal flex container with vertically centered items.
pub fn h_flex() -> Div {
    div().flex().flex_row().items_center()
}

/// Vertical flex container.
pub fn v_flex() -> Div {
    div().flex().flex_col()
}

/// Controls that can carry a selected state (for example buttons and menu triggers).
pub trait Selectable: Sized {
    fn selected(self, selected: bool) -> Self;
    fn is_selected(&self) -> bool;
}

/// Cross-control UI coordination state stored as a GPUI [`Global`].
#[derive(Default)]
pub struct GlobalState {
    suppress_text_selection: bool,
}

impl Global for GlobalState {}

impl GlobalState {
    pub fn init(cx: &mut App) {
        if cx.try_global::<Self>().is_none() {
            cx.set_global(Self::default());
        }
    }

    pub fn global(cx: &App) -> &Self {
        cx.global::<Self>()
    }

    pub fn global_mut(cx: &mut App) -> &mut Self {
        Self::init(cx);
        cx.global_mut::<Self>()
    }

    /// Marks the active pointer press so text-selection handlers leave the active selection alone.
    pub fn suppress_text_selection(cx: &mut App) {
        Self::global_mut(cx).suppress_text_selection = true;
    }

    /// Consumes and returns whether the current pointer event suppressed text selection.
    pub fn take_suppress_text_selection(cx: &mut App) -> bool {
        if !cx.has_global::<Self>() {
            return false;
        }
        std::mem::take(&mut cx.global_mut::<Self>().suppress_text_selection)
    }

    pub fn is_text_selection_suppressed(cx: &App) -> bool {
        cx.try_global::<Self>()
            .is_some_and(|state| state.suppress_text_selection)
    }
}

/// Bounds observation extension for any container element.
pub trait ElementExt: ParentElement + Sized {
    /// Invokes `callback` during prepaint with this element's window-space layout bounds.
    fn on_prepaint(
        self,
        callback: impl Fn(Bounds<Pixels>, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.child(
            canvas(
                move |bounds, window, cx| callback(bounds, window, cx),
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }
}

impl<T: ParentElement> ElementExt for T {}

/// Interaction helpers for any [`InteractiveElement`].
pub trait InteractiveElementExt: InteractiveElement + Sized {
    /// Fires `listener` when the primary mouse button double-clicks this element.
    fn on_double_click(
        self,
        listener: impl Fn(&MouseDownEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_mouse_down(MouseButton::Left, move |event, window, cx| {
            if event.click_count == 2 {
                listener(event, window, cx);
            }
        })
    }

    /// Stops scroll-wheel events from bubbling past a single-axis scroll container.
    fn lock_scroll_axis(self) -> Self {
        self.on_scroll(|_, _, cx| {
            cx.stop_propagation();
        })
    }
}

impl<T: InteractiveElement> InteractiveElementExt for T {}

/// Fluent styling helpers on any [`Styled`] element or [`StyleRefinement`].
pub trait StyledExt: Styled + Sized {
    fn h_flex(self) -> Self {
        self.flex().flex_row().items_center()
    }

    fn v_flex(self) -> Self {
        self.flex().flex_col()
    }

    fn text_ellipsis(self) -> Self {
        self.truncate()
    }

    fn refine_style(mut self, overrides: &StyleRefinement) -> Self {
        self.style().refine(overrides);
        self
    }

    /// Applies `own` as base defaults underneath any properties already set on `self`.
    fn under(self, own: StyleRefinement) -> Self {
        under(self, own)
    }
}

impl<T: Styled> StyledExt for T {}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use gpui::{
        Bounds, Context, Fill, IntoElement, Pixels, Render, TestAppContext, blue, green, px, red,
    };

    use super::*;

    #[test]
    fn under_preserves_caller_overrides_over_control_defaults() {
        // Caller sets `.bg(red())` first, then control applies `.bg(blue())` and `.p_4()` under it.
        let caller_first = div().bg(red()).h(px(32.));
        let own = StyleRefinement::default().bg(blue()).h(px(24.)).p_4();
        let mut merged = under(caller_first, own);

        let style = merged.style();
        assert_eq!(style.background, Some(Fill::from(red())));
        assert_eq!(style.size.height, Some(px(32.).into()));
        assert!(
            style.padding.top.is_some(),
            "control default fills missing slot"
        );
    }

    #[test]
    fn under_uses_control_defaults_when_caller_leaves_slot_unset() {
        let caller = div().border_1();
        let own = StyleRefinement::default().bg(green()).text_color(red());
        let mut merged = under(caller, own);

        let style = merged.style();
        assert_eq!(style.background, Some(Fill::from(green())));
        assert_eq!(style.text.color, Some(red()));
        assert!(style.border_widths.top.is_some());
    }

    #[test]
    fn refine_style_overlays_overrides_in_fluent_order() {
        let base = StyleRefinement::default().bg(blue()).text_color(red());
        let over = StyleRefinement::default().bg(green());
        let combined = base.refine_style(&over);
        assert_eq!(combined.background, Some(Fill::from(green())));
        assert_eq!(combined.text.color, Some(red()));
    }

    struct BoundsProbeView {
        seen: Rc<Cell<Option<Bounds<Pixels>>>>,
    }

    impl Render for BoundsProbeView {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            let seen = Rc::clone(&self.seen);
            div().p(px(12.)).child(
                div()
                    .w(px(120.))
                    .h(px(44.))
                    .on_prepaint(move |bounds, _, _| seen.set(Some(bounds))),
            )
        }
    }

    #[gpui::test]
    fn element_ext_on_prepaint_reports_exact_child_bounds(cx: &mut TestAppContext) {
        let seen = Rc::new(Cell::new(None));
        let probe = Rc::clone(&seen);
        let (_, visual) = cx.add_window_view(move |_, _| BoundsProbeView { seen: probe });
        visual.update(|window, cx| window.draw(cx).clear(cx));

        let bounds = seen.get().expect("on_prepaint fired");
        assert_eq!(bounds.origin.x, px(12.));
        assert_eq!(bounds.origin.y, px(12.));
        assert_eq!(bounds.size.width, px(120.));
        assert_eq!(bounds.size.height, px(44.));
    }

    #[gpui::test]
    fn global_state_suppress_text_selection_consumes_once(cx: &mut TestAppContext) {
        cx.update(|cx| {
            assert!(!GlobalState::is_text_selection_suppressed(cx));
            GlobalState::suppress_text_selection(cx);
            assert!(GlobalState::is_text_selection_suppressed(cx));
            assert!(GlobalState::take_suppress_text_selection(cx));
            assert!(!GlobalState::is_text_selection_suppressed(cx));
            assert!(!GlobalState::take_suppress_text_selection(cx));
        });
    }
}
