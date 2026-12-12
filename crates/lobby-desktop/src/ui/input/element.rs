//! Custom GPUI [`Element`] (`TextCanvas`) and host elements (`Input`, `Textarea`, `InputBase`)
//! painting shaped text, atomic inline token chips, selection highlights, IME composition
//! underlines, placeholders, and carets while exposing AccessKit `Role::TextInput` metadata.

use std::rc::Rc;

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, CursorStyle, DispatchPhase, Element,
    ElementId, ElementInputHandler, Entity, Focusable as _, GlobalElementId, Hitbox,
    HitboxBehavior, Hsla, InspectorElementId, InteractiveElement as _, IntoElement, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement as _, Pixels,
    Refineable as _, RenderOnce, Role, ScrollEvent, ShapedLine, SharedString, Size,
    StatefulInteractiveElement as _, Style, StyleRefinement, Styled, TextAlign, TextRun, Window,
    div, fill, point, prelude::FluentBuilder as _, px, relative, size,
};

use crate::ui::test_probe::{TestSupportExt as _, TestSupportMetaExt as _};

use super::{
    Backspace, Cancel, Copy, Cut, Delete, DeleteWordLeft, DeleteWordRight, Down, End, Enter, Home,
    Left, MoveToEnd, MoveToStart, Paste, Redo, Right, SecondaryEnter, SelectAll, SelectDown,
    SelectEnd, SelectHome, SelectLeft, SelectRight, SelectUp, SelectWordLeft, SelectWordRight,
    ShiftEnter, TEXT_INPUT_CONTEXT, Undo, Up, WordLeft, WordRight,
    layout::{LayoutParams, RowItem, TextLayout, build_layout},
    state::{InputBaseState, InputModeKind, InputState, TextareaState},
    text::MASK_CHAR,
    tokens::InlineTokenContext,
};

/// Callback rendering one atomic inline token chip inside a text input.
pub type TokenRenderer = Rc<dyn Fn(&InlineTokenContext, &mut Window, &mut App) -> AnyElement>;

/// Single-line text input element backed by [`InputState`].
#[derive(IntoElement)]
pub struct Input {
    base: InputBase<super::state::SingleLine>,
}

impl Input {
    pub fn new(state: &Entity<InputState>) -> Self {
        Self {
            base: InputBase::new(state),
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.base = self.base.id(id);
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.base = self.base.accessibility_label(label);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.base = self.base.disabled(disabled);
        self
    }

    pub fn token<R: IntoElement>(
        mut self,
        render: impl Fn(&InlineTokenContext, &mut Window, &mut App) -> R + 'static,
    ) -> Self {
        self.base = self.base.token(render);
        self
    }
}

impl Styled for Input {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Input {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.base.render(window, cx)
    }
}

/// Multi-line text input element backed by [`TextareaState`] with inline token chip support.
#[derive(IntoElement)]
pub struct Textarea {
    base: InputBase<super::state::MultiLine>,
}

impl Textarea {
    pub fn new(state: &Entity<TextareaState>) -> Self {
        Self {
            base: InputBase::new(state),
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.base = self.base.id(id);
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.base = self.base.accessibility_label(label);
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.base = self.base.disabled(disabled);
        self
    }

    pub fn token<R: IntoElement>(
        mut self,
        render: impl Fn(&InlineTokenContext, &mut Window, &mut App) -> R + 'static,
    ) -> Self {
        self.base = self.base.token(render);
        self
    }
}

impl Styled for Textarea {
    fn style(&mut self) -> &mut StyleRefinement {
        self.base.style()
    }
}

impl RenderOnce for Textarea {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        self.base.render(window, cx)
    }
}

/// Interactive keyboard, focus, AccessKit, and `.test_support()` host for any [`InputBaseState`].
#[derive(IntoElement)]
pub struct InputBase<M: InputModeKind> {
    id: Option<ElementId>,
    state: Entity<InputBaseState<M>>,
    accessibility_label: Option<SharedString>,
    disabled_override: Option<bool>,
    token_renderer: Option<TokenRenderer>,
    style: StyleRefinement,
}

impl<M: InputModeKind> InputBase<M> {
    pub fn new(state: &Entity<InputBaseState<M>>) -> Self {
        Self {
            id: None,
            state: state.clone(),
            accessibility_label: None,
            disabled_override: None,
            token_renderer: None,
            style: StyleRefinement::default(),
        }
    }

    pub fn id(mut self, id: impl Into<ElementId>) -> Self {
        self.id = Some(id.into());
        self
    }

    pub fn accessibility_label(mut self, label: impl Into<SharedString>) -> Self {
        self.accessibility_label = Some(label.into());
        self
    }

    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled_override = Some(disabled);
        self
    }

    pub fn token<R: IntoElement>(
        mut self,
        render: impl Fn(&InlineTokenContext, &mut Window, &mut App) -> R + 'static,
    ) -> Self {
        self.token_renderer = Some(Rc::new(move |ctx, window, cx| {
            render(ctx, window, cx).into_any_element()
        }));
        self
    }
}

impl<M: InputModeKind> Styled for InputBase<M> {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl<M: InputModeKind> RenderOnce for InputBase<M> {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state_ref = self.state.read(cx);
        let focus = state_ref.focus_handle(cx);
        let disabled = self.disabled_override.unwrap_or(state_ref.is_disabled());
        let a11y = state_ref.accessibility_ref();
        let role = a11y.role.unwrap_or(if M::MULTI_LINE {
            Role::MultilineTextInput
        } else {
            Role::TextInput
        });
        let label = self
            .accessibility_label
            .or_else(|| a11y.label.clone())
            .or_else(|| {
                let ph = state_ref.placeholder_text();
                (!ph.is_empty()).then(|| ph.clone())
            });
        let aria_value: SharedString = if state_ref.is_masked() {
            let count = state_ref.text().chars().count();
            SharedString::from(MASK_CHAR.to_string().repeat(count))
        } else {
            state_ref.value()
        };
        let id = self
            .id
            .unwrap_or_else(|| ("text-input", self.state.entity_id()).into());

        let s = self.state.clone();
        let mut root = div()
            .id(id)
            .test_support()
            .test_focus(&focus)
            .test_disabled(disabled)
            .role(role)
            .when_some(label, |d, l| d.aria_label(l))
            .aria_value(aria_value)
            .track_focus(&focus)
            .tab_stop(!disabled)
            .key_context(TEXT_INPUT_CONTEXT)
            .w_full()
            .min_w_0()
            .flex()
            .items_center()
            .when(!disabled, |d| bind_input_actions(d, &s))
            .child(TextCanvas {
                state: self.state,
                token_renderer: self.token_renderer,
                disabled,
            });
        root.style().refine(&self.style);
        root
    }
}

fn bind_input_actions<M: InputModeKind, E: gpui::InteractiveElement>(
    el: E,
    state: &Entity<InputBaseState<M>>,
) -> E {
    let s = || state.clone();
    el.on_action({
        let st = s();
        move |_: &Backspace, window, cx| st.update(cx, |s, cx| s.backspace(window, cx))
    })
    .on_action({
        let st = s();
        move |_: &Delete, window, cx| st.update(cx, |s, cx| s.delete(window, cx))
    })
    .on_action({
        let st = s();
        move |_: &DeleteWordLeft, window, cx| st.update(cx, |s, cx| s.delete_word_left(window, cx))
    })
    .on_action({
        let st = s();
        move |_: &DeleteWordRight, window, cx| {
            st.update(cx, |s, cx| s.delete_word_right(window, cx))
        }
    })
    .on_action({
        let st = s();
        move |_: &Left, window, cx| st.update(cx, |s, cx| s.move_left(false, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &Right, window, cx| st.update(cx, |s, cx| s.move_right(false, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &Up, window, cx| st.update(cx, |s, cx| s.move_up(false, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &Down, window, cx| st.update(cx, |s, cx| s.move_down(false, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &SelectLeft, window, cx| st.update(cx, |s, cx| s.move_left(true, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &SelectRight, window, cx| st.update(cx, |s, cx| s.move_right(true, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &SelectUp, window, cx| st.update(cx, |s, cx| s.move_up(true, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &SelectDown, window, cx| st.update(cx, |s, cx| s.move_down(true, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &WordLeft, window, cx| st.update(cx, |s, cx| s.move_word_left(false, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &WordRight, window, cx| st.update(cx, |s, cx| s.move_word_right(false, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &SelectWordLeft, window, cx| {
            st.update(cx, |s, cx| s.move_word_left(true, window, cx))
        }
    })
    .on_action({
        let st = s();
        move |_: &SelectWordRight, window, cx| {
            st.update(cx, |s, cx| s.move_word_right(true, window, cx))
        }
    })
    .on_action({
        let st = s();
        move |_: &Home, window, cx| st.update(cx, |s, cx| s.move_home(false, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &End, window, cx| st.update(cx, |s, cx| s.move_end(false, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &SelectHome, window, cx| st.update(cx, |s, cx| s.move_home(true, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &SelectEnd, window, cx| st.update(cx, |s, cx| s.move_end(true, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &MoveToStart, window, cx| st.update(cx, |s, cx| s.move_to_start(false, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &MoveToEnd, window, cx| st.update(cx, |s, cx| s.move_to_end(false, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &SelectAll, window, cx| st.update(cx, |s, cx| s.select_all(window, cx))
    })
    .on_action({
        let st = s();
        move |_: &Copy, _window, cx| st.update(cx, |s, cx| s.copy(cx))
    })
    .on_action({
        let st = s();
        move |_: &Cut, window, cx| st.update(cx, |s, cx| s.cut(window, cx))
    })
    .on_action({
        let st = s();
        move |_: &Paste, window, cx| st.update(cx, |s, cx| s.paste(window, cx))
    })
    .on_action({
        let st = s();
        move |_: &Undo, window, cx| st.update(cx, |s, cx| s.undo(window, cx))
    })
    .on_action({
        let st = s();
        move |_: &Redo, window, cx| st.update(cx, |s, cx| s.redo(window, cx))
    })
    .on_action({
        let st = s();
        move |_: &Enter, window, cx| st.update(cx, |s, cx| s.enter(false, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &ShiftEnter, window, cx| st.update(cx, |s, cx| s.enter(true, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &SecondaryEnter, window, cx| st.update(cx, |s, cx| s.enter(true, window, cx))
    })
    .on_action({
        let st = s();
        move |_: &Cancel, window, cx| {
            if !st.update(cx, |s, cx| s.cancel(window, cx)) {
                cx.propagate();
            }
        }
    })
    .on_key_down({
        let st = s();
        move |ev: &gpui::KeyDownEvent, window, cx| {
            if ev.keystroke.key == "escape" && st.update(cx, |s, cx| s.cancel(window, cx)) {
                cx.stop_propagation();
            }
        }
    })
}

struct TextCanvas<M: InputModeKind> {
    state: Entity<InputBaseState<M>>,
    token_renderer: Option<TokenRenderer>,
    disabled: bool,
}

struct CanvasLayout {
    token_elements: Vec<(usize, AnyElement)>,
    token_sizes: Vec<Size<Pixels>>,
}

struct CanvasPrepaint {
    layout: TextLayout,
    hitbox: Hitbox,
    token_elements: Vec<(usize, AnyElement)>,
    placeholder_line: Option<ShapedLine>,
    selection_rects: Vec<Bounds<Pixels>>,
    caret_bounds: Option<Bounds<Pixels>>,
    selection_color: Hsla,
    caret_color: Hsla,
}

fn measure_tokens<M: InputModeKind>(
    state: &Entity<InputBaseState<M>>,
    renderer: Option<&TokenRenderer>,
    disabled: bool,
    font_size: Pixels,
    line_height: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> (Vec<(usize, AnyElement)>, Vec<Size<Pixels>>) {
    let (tokens, selected_range) = {
        let s = state.read(cx);
        (s.tokens().to_vec(), s.selected_range())
    };
    if tokens.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut elements = Vec::with_capacity(tokens.len());
    let mut sizes = Vec::with_capacity(tokens.len());
    let space = size(AvailableSpace::MinContent, AvailableSpace::MinContent);
    for (idx, span) in tokens.iter().enumerate() {
        let selected = !selected_range.is_empty()
            && span.range.start >= selected_range.start
            && span.range.end <= selected_range.end;
        let ctx = InlineTokenContext::new(span, selected, disabled, font_size, line_height);
        let mut el = match renderer {
            Some(render) => render(&ctx, window, cx),
            None => div()
                .text_size(font_size)
                .line_height(line_height)
                .child(span.token.label().clone())
                .into_any_element(),
        };
        let sz = el.layout_as_root(space, window, cx);
        sizes.push(sz);
        elements.push((idx, el));
    }
    (elements, sizes)
}

impl<M: InputModeKind> Element for TextCanvas<M> {
    type RequestLayoutState = CanvasLayout;
    type PrepaintState = CanvasPrepaint;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let text_style = window.text_style();
        let rem = window.rem_size();
        let font = text_style.font();
        let font_size = text_style.font_size.to_pixels(rem);
        let line_height = text_style.line_height_in_pixels(rem);

        // Measure inline token chips before entering `request_measured_layout` so Taffy's layout
        // engine is never re-entered while taken out of `Window`.
        let (token_elements, token_sizes) = measure_tokens(
            &self.state,
            self.token_renderer.as_ref(),
            self.disabled,
            font_size,
            line_height,
            window,
            cx,
        );

        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.min_size.width = px(0.).into(); // px: allow flex shrinking
        style.flex_grow = 1.0;

        let state = self.state.clone();
        let measured_token_sizes = token_sizes.clone();

        // Capture the element's text style above because `request_measured_layout` runs after
        // ancestor `with_text_style` scopes have popped.
        let layout_id =
            window.request_measured_layout(style, move |known, available, window, cx| {
                let (
                    text,
                    tokens,
                    marked_range,
                    masked,
                    paddings,
                    editor_style,
                    min_rows,
                    max_rows,
                ) = {
                    let s = state.read(cx);
                    (
                        s.text().to_owned(),
                        s.tokens().to_vec(),
                        s.marked_range(),
                        s.is_masked(),
                        s.editor_paddings(),
                        s.editor_style_ref(),
                        s.min_rows(),
                        s.max_rows(),
                    )
                };

                let pad_x = paddings.left + paddings.right;
                let pad_y = paddings.top + paddings.bottom;
                let width = known
                    .width
                    .or(match available.width {
                        AvailableSpace::Definite(w) => Some(w),
                        _ => None,
                    })
                    .unwrap_or(px(0.)); // px: unconstrained fallback width

                if !M::MULTI_LINE {
                    let height = known.height.unwrap_or(line_height + pad_y);
                    return size(width, height);
                }

                let wrap_width = if width > pad_x {
                    Some((width - pad_x).max(px(1.))) // px: minimum wrap width
                } else {
                    None
                };
                let params = LayoutParams {
                    text: &text,
                    tokens: &tokens,
                    token_sizes: &measured_token_sizes,
                    marked_range,
                    masked,
                    font: font.clone(),
                    font_size,
                    line_height,
                    text_color: editor_style.foreground,
                    wrap_width,
                };
                let layout = build_layout(&params, window);
                let min_h = line_height * (min_rows as f32) + pad_y;
                let max_h = max_rows.map(|r| line_height * (r as f32) + pad_y);
                let natural_h = layout.content_size.height + pad_y;
                let height = known.height.unwrap_or_else(|| {
                    let h = natural_h.max(min_h);
                    match max_h {
                        Some(max) => h.min(max),
                        None => h,
                    }
                });
                size(width, height)
            });

        (
            layout_id,
            CanvasLayout {
                token_elements,
                token_sizes,
            },
        )
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let text_style = window.text_style();
        let rem = window.rem_size();
        let font = text_style.font();
        let font_size = text_style.font_size.to_pixels(rem);
        let line_height = text_style.line_height_in_pixels(rem);

        let (
            text,
            placeholder,
            tokens,
            marked_range,
            masked,
            selected_range,
            cursor,
            paddings,
            editor_style,
            has_selection_focus,
            show_caret,
        ) = {
            let s = self.state.read(cx);
            (
                s.text().to_owned(),
                s.placeholder_text().clone(),
                s.tokens().to_vec(),
                s.marked_range(),
                s.is_masked(),
                s.selected_range(),
                s.cursor(),
                s.editor_paddings(),
                s.editor_style_ref(),
                !self.disabled && s.has_selection_focus(window, cx),
                !self.disabled && s.is_caret_visible(window, cx),
            )
        };

        let mut token_elements = std::mem::take(&mut request_layout.token_elements);
        let token_sizes = &request_layout.token_sizes;

        let pad_x = paddings.left + paddings.right;
        let pad_y = paddings.top + paddings.bottom;
        let viewport_w = (bounds.size.width - pad_x).max(Pixels::ZERO);
        let viewport_h = (bounds.size.height - pad_y).max(Pixels::ZERO);
        let content_origin = point(
            bounds.origin.x + paddings.left,
            bounds.origin.y + paddings.top,
        );
        let wrap_width = if M::MULTI_LINE && viewport_w > Pixels::ZERO {
            Some(viewport_w)
        } else {
            None
        };

        let text_color = if self.disabled {
            editor_style.muted_foreground
        } else {
            editor_style.foreground
        };
        let params = LayoutParams {
            text: &text,
            tokens: &tokens,
            token_sizes,
            marked_range: marked_range.clone(),
            masked,
            font: font.clone(),
            font_size,
            line_height,
            text_color,
            wrap_width,
        };
        let mut layout = build_layout(&params, window);
        layout.content_origin = content_origin;
        layout.viewport_size = size(viewport_w, viewport_h);

        // Vertically center single-line text when the host frame is taller than one line.
        if !M::MULTI_LINE && viewport_h > layout.content_size.height {
            layout.content_origin.y += (viewport_h - layout.content_size.height) * 0.5;
        }

        let scroll_offset = self.state.update(cx, |s, _| {
            s.set_layout(layout.clone());
            s.scroll_caret_into_view();
            s.scroll_offset()
        });
        layout.scroll_offset = scroll_offset;

        // Prepaint inline token chips at their exact laid-out positions.
        let origin_x = layout.content_origin.x - layout.scroll_offset.x;
        let origin_y = layout.content_origin.y - layout.scroll_offset.y;
        for row in &layout.rows {
            for item in &row.items {
                if let RowItem::Token {
                    token_index,
                    x,
                    height,
                    ..
                } = item
                    && let Some((_, el)) = token_elements.get_mut(*token_index)
                {
                    let tok_origin = point(
                        origin_x + *x,
                        origin_y + row.y + (row.height - *height) * 0.5,
                    );
                    el.prepaint_at(tok_origin, window, cx);
                }
            }
        }

        let placeholder_line =
            if text.is_empty() && marked_range.is_none() && !placeholder.is_empty() {
                let run = TextRun {
                    len: placeholder.len(),
                    font,
                    color: editor_style.muted_foreground,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                Some(
                    window
                        .text_system()
                        .shape_line(placeholder, font_size, &[run], None),
                )
            } else {
                None
            };

        let selection_rects = if has_selection_focus && !selected_range.is_empty() {
            layout.selection_rects(&selected_range)
        } else {
            Vec::new()
        };
        let caret_bounds = if show_caret && selected_range.is_empty() {
            Some(layout.caret_bounds(cursor))
        } else {
            None
        };

        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);

        CanvasPrepaint {
            layout,
            hitbox,
            token_elements,
            placeholder_line,
            selection_rects,
            caret_bounds,
            selection_color: editor_style.selection,
            caret_color: editor_style.caret,
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.state.read(cx).focus_handle(cx);
        if !self.disabled {
            window.handle_input(
                &focus_handle,
                ElementInputHandler::new(bounds, self.state.clone()),
                cx,
            );
            window.set_cursor_style(CursorStyle::IBeam, &prepaint.hitbox);
        }

        let origin_x = prepaint.layout.content_origin.x - prepaint.layout.scroll_offset.x;
        let origin_y = prepaint.layout.content_origin.y - prepaint.layout.scroll_offset.y;

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for rect in &prepaint.selection_rects {
                window.paint_quad(fill(*rect, prepaint.selection_color));
            }

            if let Some(placeholder) = &prepaint.placeholder_line {
                let _ = placeholder.paint(
                    prepaint.layout.content_origin,
                    prepaint.layout.line_height,
                    TextAlign::Left,
                    None,
                    window,
                    cx,
                );
            } else {
                for row in &prepaint.layout.rows {
                    let row_top = origin_y + row.y;
                    for item in &row.items {
                        match item {
                            RowItem::Text { x, line, .. } => {
                                let _ = line.paint(
                                    point(origin_x + *x, row_top),
                                    row.height,
                                    TextAlign::Left,
                                    None,
                                    window,
                                    cx,
                                );
                            }
                            RowItem::Token { token_index, .. } => {
                                if let Some((_, el)) = prepaint.token_elements.get_mut(*token_index)
                                {
                                    el.paint(window, cx);
                                }
                            }
                        }
                    }
                }
            }

            if let Some(caret) = prepaint.caret_bounds {
                window.paint_quad(fill(caret, prepaint.caret_color));
            }
        });

        if self.disabled {
            return;
        }

        // Mouse and scroll listeners share the exact hitbox and layout painted above.
        let state_down = self.state.clone();
        let hitbox_down = prepaint.hitbox.clone();
        window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            if !hitbox_down.is_hovered(window) && !bounds.contains(&ev.position) {
                return;
            }
            match ev.button {
                MouseButton::Left => {
                    state_down.update(cx, |s, cx| {
                        s.on_mouse_down(ev.position, ev.click_count, ev.modifiers, window, cx);
                    });
                    cx.stop_propagation();
                }
                MouseButton::Right => {
                    state_down.update(cx, |s, cx| {
                        s.focus(window, cx);
                        s.on_right_click(ev.position, window, cx);
                    });
                }
                _ => {}
            }
        });

        let state_move = self.state.clone();
        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            if ev.pressed_button == Some(MouseButton::Left) {
                state_move.update(cx, |s, cx| s.on_mouse_move(ev.position, window, cx));
            } else {
                state_move.update(cx, |s, cx| s.on_mouse_up(cx));
            }
        });

        let state_up = self.state.clone();
        window.on_mouse_event(move |ev: &MouseUpEvent, phase, _window, cx| {
            if phase != DispatchPhase::Bubble || ev.button != MouseButton::Left {
                return;
            }
            state_up.update(cx, |s, cx| s.on_mouse_up(cx));
        });

        if M::MULTI_LINE {
            let state_scroll = self.state.clone();
            window.on_mouse_event(move |ev: &ScrollEvent, phase, _window, cx| {
                if phase != DispatchPhase::Bubble || !bounds.contains(&ev.position) {
                    return;
                }
                let consumed = state_scroll.update(cx, |s, cx| s.on_scroll(ev.delta, cx));
                if consumed {
                    cx.stop_propagation();
                }
            });
        }
    }
}
