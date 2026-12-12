//! Lobby's switch built directly on `gpui`: Space and Enter activation, `:focus-visible` ring,
//! `Role::Switch` accessibility, disabled state, and smooth thumb travel.
//!
//! ```ignore
//! Switch::new("share-let-draw")
//!     .checked(on)
//!     .accessibility_label("Let others draw")
//!     .on_change(|next, window, cx| ..)
//! ```

use std::rc::Rc;

use gpui::{
    AnyElement, App, Background, ElementId, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Refineable as _, RenderOnce, Role, SharedString,
    StatefulInteractiveElement as _, StyleRefinement, Styled, Toggled, Window, div,
    prelude::FluentBuilder as _,
};

use super::{
    PRESSABLE, contrast, focus, focus_visible, key, motion,
    motion_core::transition,
    test_probe::{TestSupportExt as _, TestSupportMetaExt as _},
    theme::ActiveTheme as _,
};
use crate::scale::{device, u};

const TRACK: (f32, f32) = (36., 20.);
const THUMB: f32 = 16.;
const TRACK_SMALL: (f32, f32) = (28., 16.);
const THUMB_SMALL: f32 = 12.;
const INSET: f32 = 2.;

type Change = Rc<dyn Fn(bool, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Switch {
    id: ElementId,
    style: StyleRefinement,
    checked: bool,
    disabled: bool,
    small: bool,
    embedded: bool,
    accessibility_label: Option<SharedString>,
    on_change: Option<Change>,
}

impl Switch {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self {
            id: id.into(),
            style: StyleRefinement::default(),
            checked: false,
            disabled: false,
            small: false,
            embedded: false,
            accessibility_label: None,
            on_change: None,
        }
    }

    /// The value the owner holds: the switch only asks for the next one, through
    /// [`Self::on_change`].
    pub fn checked(mut self, checked: bool) -> Self {
        self.checked = checked;
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// The compact switch, for a bar's height.
    pub fn small(mut self) -> Self {
        self.small = true;
        self
    }

    /// The switch is the end of a line that takes the press and the focus: it is no tab stop of
    /// its own and draws no ring, which the line would clip.
    pub fn embedded(mut self) -> Self {
        self.embedded = true;
        self
    }

    /// The name a screen reader announces. A switch has no text of its own.
    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    /// Runs with the value a press or key asks for.
    pub fn on_change(mut self, handler: impl Fn(bool, &mut Window, &mut App) + 'static) -> Self {
        self.on_change = Some(Rc::new(handler));
        self
    }
}

impl Styled for Switch {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for Switch {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (checked, disabled) = (self.checked, self.disabled);
        let ((track_w, track_h), thumb) = if self.small {
            (TRACK_SMALL, THUMB_SMALL)
        } else {
            (TRACK, THUMB)
        };
        let theme = cx.theme();
        let colours = contrast::colours(cx);
        let checked_bg: Background = colours.switch_tracks[contrast::sample(1.)].into();
        let unchecked_bg: Background = colours.switch_tracks[0].into();
        // GPUI multiplies each primitive's alpha by the element's opacity, so fading the whole
        // control would let the track show through the thumb. Fading the track alone gives the
        // pixels a grouped fade would: the thumb is the page's colour.
        let disabled_bg = if checked { checked_bg } else { unchecked_bg }.opacity(0.5);
        let (clear, ring_color, muted) = (theme.transparent, theme.ring, theme.muted_foreground);
        let radius = if theme.radius >= device(4., window) {
            device(track_h, window)
        } else {
            theme.radius
        };
        let tab_stop = !self.embedded && !disabled;
        let handle = focus_visible::keyed_focus_handle(self.id.clone(), tab_stop, window, cx);
        let focused = focus_visible::is_handle_focus_visible(&handle, window, cx)
            && !self.embedded
            && !disabled;

        // The thumb's place and the track's colour follow one transition value so the track never
        // jumps ahead of the travelling thumb.
        let on = transition(
            (self.id.clone(), "thumb"),
            if checked { 1_f32 } else { 0. },
            motion::respond(),
            window,
            cx,
        );
        let sample = contrast::sample(on);
        let track_bg: Background = if disabled {
            disabled_bg
        } else {
            contrast::colours(cx).switch_tracks[sample].into()
        };
        let thumb_bg: Background = contrast::colours(cx).switch_thumbs[sample].into();
        let thumb_x: Pixels = device(track_w - thumb - INSET * 2., window) * on;

        let mut track = div()
            .id((self.id.clone(), "track"))
            .relative()
            .w(u(track_w))
            .h(u(track_h))
            .flex_shrink_0()
            .rounded(radius)
            .flex()
            .items_center()
            .border_1()
            .border_color(clear)
            .p_px()
            .bg(track_bg);
        let ring: Option<AnyElement> = focused.then(|| focus::ring(track.style(), window, cx));
        let track = track
            .when(focused, |track| track.border_color(ring_color))
            .child(
                div()
                    .relative()
                    .rounded(radius)
                    .size(u(thumb))
                    .left(thumb_x)
                    .bg(thumb_bg)
                    .shadow(key::knob(thumb_bg, window, cx)),
            )
            .children(ring);

        let on_click = self.on_change;
        let mut root = div()
            .id(self.id)
            .role(Role::Switch)
            .aria_toggled(if checked {
                Toggled::True
            } else {
                Toggled::False
            })
            .tab_stop(tab_stop)
            .track_focus(&handle)
            .when(tab_stop, |root| root.key_context(PRESSABLE))
            .when(disabled, |root| root.text_color(muted).cursor_not_allowed())
            .when_some(self.accessibility_label, |root, label| {
                root.aria_label(label)
            })
            .when(!disabled, |root| {
                root.when_some(on_click, |root, on_click| {
                    root.on_click(move |_, window, cx| on_click(!checked, window, cx))
                })
            });
        root.style().refine(&self.style);
        root.child(track)
            .test_support()
            .test_focus(&handle)
            .test_disabled(disabled)
    }
}
