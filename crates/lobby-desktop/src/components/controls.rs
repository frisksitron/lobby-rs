//! Fields, selects and dialogs at the heights of the surface they stand on (see `ui::Size`), so a
//! page never sizes a control by hand.

use gpui_kit::{
    App, Entity, FontWeight, InteractiveElement as _, IntoElement, ParentElement as _,
    SharedString, Styled as _, Window,
    assets::IconName,
    base::{actions::Cancel, input::InputState},
    div,
};

use super::PAGE_CONTROL_H;
use crate::kit::{
    ActiveTheme as _, WindowExt as _,
    dialog::{AlertDialog, DialogFooter},
    searchable_list::{SearchableListDelegate, SearchableListItem},
    select::{Select, SelectState},
};
use crate::scale::u;
use crate::ui;

pub(crate) const DIALOG_HEADER_H: f32 = 44.;
pub(crate) const DIALOG_PAD_X: f32 = 16.;
pub(crate) const DIALOG_PAD_Y: f32 = 14.;

/// Shared edge-to-edge header bar for dialogs opened with `.close_button(false).p_0()`.
pub(crate) fn dialog_header<T: Into<SharedString>>(
    title: T,
    close_id: &'static str,
    cx: &App,
) -> impl IntoElement + use<T> {
    let theme = cx.theme();
    div()
        .h(u(DIALOG_HEADER_H))
        .flex_shrink_0()
        .flex()
        .items_center()
        .justify_between()
        .gap_3()
        .px(u(DIALOG_PAD_X))
        .border_b_1()
        .border_color(theme.border)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.foreground)
                .child(title.into()),
        )
        .child(
            ui::Button::new(close_id)
                .debug_selector(move || close_id.into())
                .size(ui::Size::Bar)
                .icon(IconName::Close)
                .accessibility_label("Close")
                .tooltip("Close")
                .on_click(|_, window, cx| window.dispatch_action(Box::new(Cancel), cx)),
        )
}

pub fn step_input(state: &Entity<InputState>, id: &'static str) -> ui::Field {
    ui::Field::new(state).id(id).size(ui::Size::Step)
}

/// An alert that asks before something that cannot be undone: Cancel, then the action in the danger
/// colour, both at the page control height. The kit's own alert footer takes no size, so this one
/// brings its own buttons. Cancel takes focus on open so Tab reaches the confirming button and
/// Enter activates the focused button; Esc cancels.
pub fn confirm_alert(
    alert: AlertDialog,
    cancel_label: &'static str,
    ok_label: &'static str,
    on_cancel: impl Fn(&mut Window, &mut App) + Clone + 'static,
    on_ok: impl Fn(&mut Window, &mut App) + Clone + 'static,
) -> AlertDialog {
    let (cancel_key, ok_key) = (on_cancel.clone(), on_ok.clone());
    let footer = DialogFooter::new()
        .child(
            ui::Button::new("confirm-cancel")
                .size(ui::Size::Page)
                .label(cancel_label)
                .on_click(move |_, window, cx| {
                    on_cancel(window, cx);
                    window.close_dialog(cx);
                }),
        )
        .child(
            ui::Button::new("confirm-ok")
                .variant(ui::Variant::Destructive)
                .size(ui::Size::Page)
                .label(ok_label)
                .on_click(move |_, window, cx| {
                    on_ok(window, cx);
                    window.close_dialog(cx);
                }),
        );
    alert
        .confirm()
        .footer(footer)
        .on_cancel(move |_, window, cx| {
            cancel_key(window, cx);
            true
        })
        .on_ok(move |_, window, cx| {
            ok_key(window, cx);
            true
        })
}

/// A page's select at the page control height, at its row's full width unless the caller sets one.
pub fn page_select<D>(state: &Entity<SelectState<D>>, label: &'static str, cx: &App) -> Select<D>
where
    D: SearchableListDelegate + 'static,
    <D::Item as SearchableListItem>::Value: PartialEq + Clone,
{
    Select::new(state)
        .border_color(ui::contrast::colours(cx).field_edge)
        .h(u(PAGE_CONTROL_H))
        .rounded(u(crate::scale::CONTROL_RADIUS))
        .text_size(u(super::BODY_TEXT_SIZE))
        .line_height(u(super::BODY_LINE_HEIGHT))
        .accessibility_label(label)
}
