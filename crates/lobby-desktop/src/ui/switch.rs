//! Lobby's switch. `base::Switch` owns the toggle: Space and Enter, focus, the accessibility role
//! and the disabled state; this draws the track, the thumb and their travel.
//!
//! ```ignore
//! Switch::new("share-let-draw")
//!     .checked(on)
//!     .accessibility_label("Let others draw")
//!     .on_change(|next, window, cx| ..)
//! ```

use std::rc::Rc;

use gpui_kit::{
    AnyElement, App, Background, ElementId, IntoElement, ParentElement as _, Pixels,
    Refineable as _, RenderOnce, SharedString, StyleRefinement, Styled, Window,
    base::{self, SwitchThumb, SwitchTrack, transition},
    prelude::FluentBuilder as _,
};

use super::{contrast, focus, key, motion};
use crate::{
    kit::ActiveTheme as _,
    scale::{device, u},
};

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
        let handle = window
            .use_keyed_state(self.id.clone(), cx, |_, cx| cx.focus_handle())
            .read(cx)
            .clone();
        let focused = handle.is_focused(window) && !self.embedded && !disabled;

        // The thumb's place and the track's colour are geometry and paint, not semantic states: a
        // checked style would outrank the instance style, and would colour the track at once
        // while the thumb still travels. Both follow one value.
        let on = transition(
            (self.id.clone(), "thumb"),
            if checked { 1_f32 } else { 0. },
            motion::respond(),
            window,
            cx,
        );
        let sample = contrast::sample(on);
        let track_bg = contrast::colours(cx).switch_tracks[sample];
        let thumb_bg: Background = contrast::colours(cx).switch_thumbs[sample].into();
        let thumb_x: Pixels = device(track_w - thumb - INSET * 2., window) * on;

        let mut track = SwitchTrack::new((self.id.clone(), "track"))
            .checked(checked)
            .disabled(disabled)
            .w(u(track_w))
            .h(u(track_h))
            .flex_shrink_0()
            .rounded(radius)
            .flex()
            .items_center()
            .border_1()
            .border_color(clear)
            .p_px()
            .bg(track_bg)
            .styles(|styles| styles.disabled(|style| style.bg(disabled_bg)));
        let ring: Option<AnyElement> = focused.then(|| focus::ring(track.style(), window, cx));
        let track = track
            .when(focused, |track| track.border_color(ring_color))
            .child(
                SwitchThumb::new(checked)
                    .rounded(radius)
                    .size(u(thumb))
                    .left(thumb_x)
                    .bg(thumb_bg)
                    .shadow(key::knob(thumb_bg, window, cx)),
            )
            .children(ring);

        let on_change = self.on_change;
        let mut root = base::Switch::new(self.id)
            .checked(checked)
            .disabled(disabled)
            .tab_stop(!self.embedded)
            .track_focus(&handle)
            .styles(|styles| styles.disabled(|style| style.text_color(muted).cursor_not_allowed()))
            .when_some(self.accessibility_label, |root, label| {
                root.accessibility_label(label)
            })
            .when_some(on_change, |root, on_change| {
                root.on_change(move |next, _, window, cx| on_change(next, window, cx))
            });
        root.style().refine(&self.style);
        root.child(track)
    }
}
