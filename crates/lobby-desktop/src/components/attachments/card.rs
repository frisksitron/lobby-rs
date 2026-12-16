//! A Message's attachments in the feed: a picture in the box its preview's size reserves, or a
//! compact file card. The box is known before any byte arrives, so nothing moves when the image
//! lands. The file card is also the composer's draft chip, which shows its upload as it goes.

use std::{f32::consts::TAU, rc::Rc, time::Duration};

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Bounds, ClickEvent, Context, Div, ElementId,
    Entity, FontWeight, Hsla, ImageSource, InteractiveElement as _, IntoElement, KeyDownEvent,
    MouseButton, ObjectFit, ParentElement, Path, PathBuilder, Pixels, Refineable as _, Rems,
    RenderOnce, Role, SharedString, StatefulInteractiveElement as _, StyleRefinement, Styled,
    StyledImage as _, Window, black, canvas, div, img, point, prelude::FluentBuilder as _,
    relative, white,
};
use lobby_client::{Variant, copy, files::open_allowed, picture};
use lobby_protocol::{Attachment, BlobId, Preview};

use super::media_images::{MediaImages, PictureOf, Slot};
use crate::components::{
    BORDER,
    context_menu::{menu_frame, menu_item},
    emotes::EmotePictureOf,
    feed::ChangeMessage,
    nested_radius,
};
use crate::scale::u;
use crate::ui::{
    self, ActiveTheme as _, ClickHandler, Icon, IconName, Skeleton, TestSupportExt as _,
    menu::{ContextMenuExt as _, PopupMenu},
    motion::{Transition, transition},
    v_flex,
};

pub const PICTURE_MAX_W: f32 = 360.;
pub const PICTURE_MAX_H: f32 = 240.;
pub const PICTURE_MIN: f32 = 48.;
pub const CARD_GAP: f32 = 6.;

/// What a card asks of an attachment: the preview dialog, or straight to one of its actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardAction {
    View,
    Open,
    Save,
}

pub type OpenAttachment = Rc<dyn Fn(&Attachment, CardAction, &mut Window, &mut App)>;

/// The preview picture a card shows for a blob.
pub type CardImages = Rc<dyn Fn(&BlobId, &mut App) -> Slot>;

/// The Lobby's previews, loaded through its [`MediaImages`].
pub fn previews(images: Entity<MediaImages>) -> CardImages {
    Rc::new(move |blob, cx| images.update(cx, |m, cx| m.slot(blob, Variant::Preview, cx)))
}

/// What a Message row draws pictures from (its attachments' previews and its author's avatar)
/// and what its menus act through.
#[derive(Clone)]
pub struct Cards {
    pub images: CardImages,
    pub avatars: PictureOf,
    pub emotes: Option<EmotePictureOf>,
    pub max_w: f32,
    pub on_open: OpenAttachment,
    pub on_change: ChangeMessage,
    pub on_mention: Option<crate::components::composer::mention_chip::OnMention>,
}

pub fn picture_box(p: Preview, max_w: f32) -> (f32, f32) {
    let (w, h) = (p.width.max(1) as f32, p.height.max(1) as f32);
    let max_w = max_w.clamp(PICTURE_MIN, PICTURE_MAX_W);
    let scale = (max_w / w).min(PICTURE_MAX_H / h).min(1.);
    (
        (w * scale).floor().max(PICTURE_MIN),
        (h * scale).floor().max(PICTURE_MIN),
    )
}

pub fn size_label(bytes: u64) -> String {
    const KB: f64 = 1024.;
    let b = bytes as f64;
    if bytes < 1024 {
        format!("{bytes} bytes")
    } else if b < KB * KB {
        format!("{:.0} KB", b / KB)
    } else if b < KB * KB * KB {
        format!("{:.1} MB", b / (KB * KB))
    } else {
        format!("{:.1} GB", b / (KB * KB * KB))
    }
}

pub fn file_icon(mime: &str) -> IconName {
    match mime.split('/').next().unwrap_or_default() {
        "image" => IconName::FileImage,
        "audio" => IconName::FileMusic,
        "video" => IconName::FilePlay,
        "text" => IconName::FileText,
        _ if mime == "application/pdf" => IconName::FileText,
        _ if mime.contains("zip") || mime.contains("compressed") => IconName::FileArchive,
        _ => IconName::File,
    }
}

pub fn kind_label(name: &str, mime: &str) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() && ext.len() <= 5 => {
            ext.to_uppercase()
        }
        _ => mime.rsplit('/').next().unwrap_or(mime).to_uppercase(),
    }
}

pub fn card_id(row: &str, j: usize) -> SharedString {
    format!("attachment-{row}-{j}").into()
}

pub fn attachment_cards(
    row: &SharedString,
    attachments: &[Attachment],
    cards: &Cards,
    pending: bool,
    cx: &mut App,
) -> Div {
    attachment_cards_with_radius(
        row,
        attachments,
        cards,
        pending,
        crate::scale::CONTROL_RADIUS,
        cx,
    )
}

pub(crate) fn attachment_cards_with_radius(
    row: &SharedString,
    attachments: &[Attachment],
    cards: &Cards,
    pending: bool,
    radius: f32,
    cx: &mut App,
) -> Div {
    let children: Vec<AnyElement> = attachments
        .iter()
        .enumerate()
        .map(|(j, a)| match picture(a) {
            Some(p) => picture_card(card_id(row, j), a, p, cards, pending, radius, cx),
            None => file_card(card_id(row, j), a, cards, pending, radius),
        })
        .collect();
    div()
        .w_full()
        .min_w_0()
        .pt_1()
        .flex()
        .flex_wrap()
        .gap(u(CARD_GAP))
        .children(children)
}

fn activates(ev: &KeyDownEvent) -> bool {
    let m = ev.keystroke.modifiers;
    !m.control
        && !m.alt
        && !m.platform
        && !m.shift
        && matches!(ev.keystroke.key.as_str(), "enter" | "space")
}

#[derive(IntoElement)]
struct PictureCard {
    id: SharedString,
    w: f32,
    h: f32,
    radius: f32,
    pending: bool,
    slot: Slot,
    attachment: Attachment,
    on_open: OpenAttachment,
}

impl RenderOnce for PictureCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let (border, muted, muted_fg, ring) = (
            theme.border,
            theme.muted,
            theme.muted_foreground,
            theme.ring,
        );
        let inner_radius = u(nested_radius(self.radius, BORDER));
        let inner: AnyElement = match self.slot {
            Slot::Ready(image) => img(image)
                .size_full()
                .rounded(inner_radius)
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
            Slot::Loading => Skeleton::new()
                .size_full()
                .rounded(inner_radius)
                .into_any_element(),
            Slot::Failed => div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    Icon::new(IconName::ImageOff)
                        .size(u(20.))
                        .text_color(muted_fg),
                )
                .into_any_element(),
        };
        let focus = window
            .use_keyed_state((ElementId::from(self.id.clone()), "focus"), cx, |_, cx| {
                cx.focus_handle().tab_stop(true)
            })
            .read(cx)
            .clone();
        let focused = focus.is_focused(window);
        let shape = StyleRefinement::default()
            .border_1()
            .rounded(u(self.radius));
        let focus_ring = focused.then(|| ui::focus_ring(&shape, window, cx));
        let open = self.on_open;
        let attachment = self.attachment;
        let name: SharedString = attachment.name.as_str().to_owned().into();
        div()
            .id(self.id)
            .test_support()
            .relative()
            .flex_shrink_0()
            .w(u(self.w))
            .h(u(self.h))
            .rounded(u(self.radius))
            .border_1()
            .border_color(if focused { ring } else { border })
            .bg(muted)
            .cursor_pointer()
            .hover(move |s| s.border_color(ring))
            .role(Role::Button)
            .aria_label(name.clone())
            .track_focus(&focus)
            .key_context(ui::PRESSABLE)
            .on_key_down({
                let (open, attachment) = (open.clone(), attachment.clone());
                move |ev, window, cx| {
                    if activates(ev) {
                        cx.stop_propagation();
                        open(&attachment, CardAction::View, window, cx);
                    }
                }
            })
            .tooltip(move |_, cx| ui::tooltip(name.clone(), cx))
            .on_click({
                let (open, attachment) = (open.clone(), attachment.clone());
                move |_, window, cx| open(&attachment, CardAction::View, window, cx)
            })
            .child(
                div()
                    .size_full()
                    .rounded(inner_radius)
                    .overflow_hidden()
                    .when(self.pending, |d| d.opacity(0.7))
                    .child(inner),
            )
            .children(focus_ring)
            .context_menu(card_menu(attachment, open))
            .occlude(true)
    }
}

fn picture_card(
    id: SharedString,
    a: &Attachment,
    p: Preview,
    cards: &Cards,
    pending: bool,
    radius: f32,
    cx: &mut App,
) -> AnyElement {
    let (w, h) = picture_box(p, cards.max_w);
    let slot = (cards.images)(&a.id, cx);
    PictureCard {
        id,
        w,
        h,
        radius,
        pending,
        slot,
        attachment: a.clone(),
        on_open: cards.on_open.clone(),
    }
    .into_any_element()
}

/// Open only for what the preview dialog lets Open: the same allowlist.
fn card_menu(
    attachment: Attachment,
    act: OpenAttachment,
) -> impl Fn(PopupMenu, &mut Window, &mut Context<PopupMenu>) -> PopupMenu + 'static {
    move |menu, window, _| {
        let mut menu = menu_frame(menu, window);
        if open_allowed(&attachment.name, &attachment.mime_type) {
            let (attachment, act) = (attachment.clone(), act.clone());
            menu = menu.item(
                menu_item("menu-open", copy::OPEN)
                    .on_click(move |_, window, cx| act(&attachment, CardAction::Open, window, cx)),
            );
        }
        let (attachment, act) = (attachment.clone(), act.clone());
        menu.item(
            menu_item("menu-save", copy::SAVE_FILE)
                .on_click(move |_, window, cx| act(&attachment, CardAction::Save, window, cx)),
        )
    }
}

fn file_card(
    id: SharedString,
    a: &Attachment,
    cards: &Cards,
    pending: bool,
    radius: f32,
) -> AnyElement {
    let open = cards.on_open.clone();
    let attachment = a.clone();
    let menu = card_menu(a.clone(), open.clone());
    let detail = format!(
        "{} · {}",
        kind_label(&a.name, &a.mime_type),
        size_label(a.size)
    );
    div()
        .id(id.clone())
        .flex_shrink_0()
        .max_w_full()
        .min_w_0()
        .child(
            FileCard::new(
                SharedString::from(format!("{id}-card")),
                CardSize::Feed,
                file_icon(&a.mime_type),
                a.name.as_str().to_owned(),
                detail,
            )
            .rounded(u(radius))
            .pending(pending)
            .on_click(move |_, window, cx| open(&attachment, CardAction::View, window, cx)),
        )
        .test_support()
        .context_menu(menu)
        .occlude(true)
        .into_any_element()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CardSize {
    Feed,
    Draft,
}

struct Metrics {
    height: f32,
    width: f32,
    media: f32,
    glyph: f32,
    pad_end: f32,
    gap: f32,
    title: f32,
    detail: f32,
    ring: f32,
}

impl CardSize {
    const fn metrics(self) -> Metrics {
        match self {
            CardSize::Feed => Metrics {
                height: 48.,
                width: 200.,
                media: 32.,
                glyph: 16.,
                pad_end: 8.,
                gap: 8.,
                title: 12.,
                detail: 11.,
                ring: 20.,
            },
            CardSize::Draft => Metrics {
                height: 40.,
                width: 176.,
                media: 28.,
                glyph: 14.,
                pad_end: 6.,
                gap: 6.,
                title: 11.,
                detail: 10.,
                ring: 14.,
            },
        }
    }

    fn media_radius(self) -> f32 {
        const fn corner(size: CardSize) -> f32 {
            let m = size.metrics();
            ui::filled_radius(crate::scale::CONTROL_RADIUS, (m.height - m.media) / 2.)
        }
        match self {
            CardSize::Feed => const { corner(CardSize::Feed) },
            CardSize::Draft => const { corner(CardSize::Draft) },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Upload {
    Waiting,
    /// This far, in percent.
    Sending(f32),
    Done,
    Failed,
}

/// A file as a card: its picture or icon, its name and one line of detail, and what it can do.
/// `Styled` dresses the card itself, for its corners and its width.
#[derive(IntoElement)]
pub struct FileCard {
    id: SharedString,
    size: CardSize,
    upload: Upload,
    pending: bool,
    icon: IconName,
    picture: Option<ImageSource>,
    title: SharedString,
    detail: SharedString,
    actions: Vec<AnyElement>,
    on_click: Option<ClickHandler>,
    tooltip: Option<SharedString>,
    style: StyleRefinement,
}

impl FileCard {
    pub fn new(
        id: impl Into<SharedString>,
        size: CardSize,
        icon: IconName,
        title: impl Into<SharedString>,
        detail: impl Into<SharedString>,
    ) -> Self {
        Self {
            id: id.into(),
            size,
            upload: Upload::Done,
            pending: false,
            icon,
            picture: None,
            title: title.into(),
            detail: detail.into(),
            actions: Vec::new(),
            on_click: None,
            tooltip: None,
            style: StyleRefinement::default(),
        }
    }

    pub fn upload(mut self, upload: Upload) -> Self {
        self.upload = upload;
        self
    }

    pub fn pending(mut self, pending: bool) -> Self {
        self.pending = pending;
        self
    }

    /// A preview picture in place of the icon.
    pub fn picture(mut self, picture: impl Into<ImageSource>) -> Self {
        self.picture = Some(picture.into());
        self
    }

    /// Controls at the card's end. They take their own presses, never the card's.
    pub fn action(mut self, action: impl IntoElement) -> Self {
        self.actions.push(action.into_any_element());
        self
    }

    pub fn on_click(
        mut self,
        handler: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_click = Some(Rc::new(handler));
        self
    }

    pub fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(text.into());
        self
    }
}

impl Styled for FileCard {
    fn style(&mut self) -> &mut StyleRefinement {
        &mut self.style
    }
}

impl RenderOnce for FileCard {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let theme = cx.theme();
        let m = self.size.metrics();
        let failed = self.upload == Upload::Failed;
        let clickable = self.on_click.is_some();
        let (border, destructive, background, foreground, muted, muted_fg, primary) = (
            theme.border,
            theme.danger,
            theme.background,
            theme.foreground,
            theme.muted,
            theme.muted_foreground,
            theme.primary,
        );
        let radius = crate::scale::device(crate::scale::CONTROL_RADIUS, window);
        let media_inset = (m.height - m.media) / 2.;
        let media_radius = u(self.size.media_radius());
        let radius = self
            .style
            .corner_radii
            .top_left
            .map_or(radius, |r| r.to_pixels(window.rem_size()));
        let percent = match self.upload {
            Upload::Sending(percent) => Some(percent.clamp(0., 100.)),
            _ => None,
        };
        let ring_id = ElementId::from((ElementId::from(self.id.clone()), "progress"));
        let busy = |color: Hsla, window: &mut Window, cx: &mut App| {
            percent.map(|p| ring(ring_id.clone(), p, u(m.ring), color, window, cx))
        };

        let has_picture = self.picture.is_some();
        let glyph = |color: Option<Hsla>| {
            Icon::new(IconName::Ban)
                .size(u(m.glyph))
                .when_some(color, |i, c| i.text_color(c))
                .into_any_element()
        };
        let slot_content = match (&self.picture, self.upload) {
            (Some(_), _) => None,
            (None, Upload::Sending(_)) => busy(primary, window, cx),
            (None, Upload::Failed) => Some(glyph(None)),
            (None, _) => Some(Icon::new(self.icon).into_any_element()),
        };
        let scrim = match self.upload {
            _ if !has_picture => None,
            Upload::Sending(_) => busy(white(), window, cx).map(|ring| (PROGRESS_SCRIM, ring)),
            Upload::Failed => Some((FAILED_SCRIM, glyph(Some(white())))),
            _ => None,
        };
        let failed_media = failed && !has_picture;
        let media = div()
            .when(self.pending, |d| d.opacity(0.7))
            .relative()
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .size(u(m.media))
            .text_size(u(m.glyph))
            .rounded(media_radius)
            .bg(if failed_media {
                destructive.opacity(0.1)
            } else {
                muted
            })
            .text_color(if failed_media {
                destructive
            } else {
                foreground
            })
            // gpui clips square, so the picture and its scrim round their own corners.
            .when_some(self.picture, |slot, picture| {
                slot.child(
                    img(picture)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded(media_radius)
                        .object_fit(ObjectFit::Cover),
                )
            })
            .children(slot_content)
            .when_some(scrim, |slot, (opacity, control)| {
                slot.child(
                    div()
                        .absolute()
                        .inset_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(media_radius)
                        .bg(black().opacity(opacity))
                        .child(control),
                )
            });

        let detail = match percent {
            Some(p) => format!("{} · {}%", self.detail, p.round() as u32).into(),
            None => self.detail,
        };
        let label_name = self.title.clone();
        let title = div()
            .max_w_full()
            .min_w_0()
            .truncate()
            .font_weight(FontWeight::MEDIUM)
            .map(|t| match percent {
                Some(_) => t.child(shimmer(self.title.clone(), cx)),
                None => t.child(self.title),
            });
        let content = v_flex()
            .max_w_full()
            .min_w_0()
            .flex_1()
            .gap_0p5()
            .line_height(relative(1.25))
            .child(title)
            .child(
                div()
                    .max_w_full()
                    .min_w_0()
                    .truncate()
                    .text_size(u(m.detail))
                    .line_height(relative(1.25))
                    .text_color(if failed { destructive } else { muted_fg })
                    .child(detail),
            );

        let id = self.id;
        let focus = clickable.then(|| {
            window
                .use_keyed_state((ElementId::from(id.clone()), "focus"), cx, |_, cx| {
                    cx.focus_handle().tab_stop(true)
                })
                .read(cx)
                .clone()
        });
        let focused = focus.as_ref().is_some_and(|f| f.is_focused(window));
        let ring_color = cx.theme().ring;
        let shape = StyleRefinement::default().border_1().rounded(radius);
        let focus_ring = focused.then(|| ui::focus_ring(&shape, window, cx));
        let mut card = div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .max_w_full()
            .min_w_0()
            .w(u(m.width))
            .h(u(m.height))
            .gap(u(m.gap))
            .pl(u(media_inset - BORDER))
            .pr(u(m.pad_end))
            .rounded(radius)
            .border_1()
            .border_color(if focused {
                ring_color
            } else if failed {
                destructive
            } else {
                border
            })
            .when(self.upload == Upload::Waiting, |c| c.border_dashed())
            .bg(background)
            .text_color(foreground)
            // Registered either way: a hover style added only sometimes stays cached.
            .hover(move |s| {
                if clickable {
                    s.bg(muted.opacity(0.5))
                } else {
                    s
                }
            })
            .line_height(relative(1.25))
            .text_size(u(m.title))
            .child(media)
            .child(content)
            .when_some(percent, |c, p| c.child(upload_bar(p, radius, primary)))
            .when_some(self.on_click.zip(focus), |c, (on_click, focus)| {
                let key_click = on_click.clone();
                c.child(
                    div()
                        .id(ElementId::from(id.clone()))
                        .test_support()
                        .role(Role::Button)
                        .aria_label(label_name)
                        .track_focus(&focus)
                        .key_context(ui::PRESSABLE)
                        .cursor_pointer()
                        .absolute()
                        .inset_0()
                        .on_key_down(move |ev, window, cx| {
                            if activates(ev) {
                                cx.stop_propagation();
                                key_click(&ClickEvent::default(), window, cx);
                            }
                        })
                        .on_click(move |event, window, cx| on_click(event, window, cx)),
                )
            })
            .when(!self.actions.is_empty(), |c| {
                c.child(
                    div()
                        .relative()
                        .flex()
                        .flex_shrink_0()
                        .items_center()
                        .gap_1()
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .children(self.actions),
                )
            })
            .children(focus_ring);
        card.style().refine(&self.style);
        match self.tooltip {
            Some(text) => card
                .id((ElementId::from(id), "card"))
                .tooltip(move |_, cx| ui::tooltip(text.clone(), cx))
                .into_any_element(),
            None => card.into_any_element(),
        }
    }
}

const PROGRESS_SCRIM: f32 = 0.35;
const FAILED_SCRIM: f32 = 0.55;

fn ring(
    id: ElementId,
    percent: f32,
    size: Rems,
    color: Hsla,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let motion = cx.theme().motion.clone();
    let easing = motion.easing_move;
    let policy = Transition::new(motion.duration_normal).ease(move |t| easing.eval(t));
    let key = ElementId::from((id.clone(), "value"));
    let shown = transition(key, percent, policy, window, cx).clamp(0., 100.);
    div()
        .id(id)
        .role(Role::ProgressIndicator)
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .line_height(relative(1.))
        .size(size)
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| paint_ring(bounds, shown, color, window),
            )
            .absolute()
            .size_full(),
        )
        .into_any_element()
}

fn paint_ring(bounds: Bounds<Pixels>, percent: f32, color: Hsla, window: &mut Window) {
    let side = f32::from(bounds.size.width.min(bounds.size.height));
    let stroke = (f32::from(bounds.size.width) * 0.15).min(5.);
    let middle = (side - stroke) / 2.;
    let inner_r = (middle - stroke / 2.).max(0.);
    let outer_r = middle + stroke / 2.;
    if let Some(track) = ring_arc_path(bounds, inner_r, outer_r, 0., TAU) {
        window.paint_path(track, color.opacity(0.2));
    }
    if percent > 0. {
        let end = (percent / 100.).clamp(0., 1.) * TAU;
        if let Some(fill) = ring_arc_path(bounds, inner_r, outer_r, 0., end) {
            window.paint_path(fill, color);
        }
    }
}

fn ring_arc_path(
    bounds: Bounds<Pixels>,
    inner_r: f32,
    outer_r: f32,
    start: f32,
    end: f32,
) -> Option<Path> {
    let sweep = end - start;
    if sweep <= 0. || outer_r <= inner_r {
        return None;
    }
    let steps = ((sweep / TAU * 48.).ceil() as usize).clamp(4, 48);
    let center = bounds.center();
    let cx = f32::from(center.x);
    let cy = f32::from(center.y);
    let at = |r: f32, angle: f32| {
        point(
            Pixels::from(cx + r * angle.sin()),
            Pixels::from(cy - r * angle.cos()),
        )
    };
    let mut path = PathBuilder::fill();
    path.move_to(at(outer_r, start));
    for i in 1..=steps {
        let angle = start + sweep * (i as f32 / steps as f32);
        path.line_to(at(outer_r, angle));
    }
    for i in (0..=steps).rev() {
        let angle = start + sweep * (i as f32 / steps as f32);
        path.line_to(at(inner_r, angle));
    }
    path.close();
    path.build().ok()
}

const BAR_THICKNESS: f32 = 2.;

/// gpui clips square, so the bar is a path whose ends follow the card's inner corners.
fn upload_bar(percent: f32, radius: Pixels, color: Hsla) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            if let Some(path) = bar_path(bounds, percent, f32::from(radius) - BORDER) {
                window.paint_path(path, color);
            }
        },
    )
    .absolute()
    .inset_0()
}

fn bar_path(bounds: Bounds<Pixels>, percent: f32, radius: f32) -> Option<Path> {
    const ROWS: usize = 6;
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let radius = radius.clamp(0., w.min(h) / 2.);
    let end = w * (percent / 100.).clamp(0., 1.);
    let top = h - BAR_THICKNESS;
    if end <= 0. || top <= 0. {
        return None;
    }
    let inset = |y: f32| {
        let below = y - (h - radius);
        if radius > 0. && below > 0. {
            radius - (radius * radius - below * below).max(0.).sqrt()
        } else {
            0.
        }
    };
    let at = |x: f32, y: f32| {
        point(
            bounds.origin.x + Pixels::from(x),
            bounds.origin.y + Pixels::from(y),
        )
    };
    let ys: Vec<f32> = (0..=ROWS)
        .map(|i| top + BAR_THICKNESS * i as f32 / ROWS as f32)
        .collect();
    let mut path = PathBuilder::fill();
    path.move_to(at(inset(top), top));
    for &y in &ys {
        path.line_to(at((w - inset(y)).min(end), y));
    }
    for &y in ys.iter().rev() {
        path.line_to(at(inset(y), y));
    }
    path.build().ok()
}

const SHIMMER_SWEEP: Duration = Duration::from_secs(2);
const SHIMMER_HALF_WIDTH: f32 = 0.3;
use crate::ui::contrast::SHIMMER_LAYERS;

fn shimmer(text: SharedString, cx: &App) -> AnyElement {
    let plain = div().relative().min_w_0().child(text.clone());
    if cx.reduce_motion() {
        return plain.into_any_element();
    }
    let band = ui::contrast::colours(cx).shimmer_band;
    plain
        .with_animation(
            ElementId::from(text.clone()),
            Animation::new(SHIMMER_SWEEP).repeat_synced(),
            move |el, phase| {
                el.children(
                    (0..SHIMMER_LAYERS)
                        .filter_map(|layer| shimmer_layer(text.clone(), phase, layer, band)),
                )
            },
        )
        .into_any_element()
}

fn shimmer_layer(text: SharedString, phase: f32, layer: usize, color: Hsla) -> Option<Div> {
    let margin = SHIMMER_HALF_WIDTH + 0.05;
    let middle = phase * (1. + 2. * margin) - margin;
    let half = SHIMMER_HALF_WIDTH * (1. - layer as f32 / SHIMMER_LAYERS as f32);
    let (left, right) = ((middle - half).max(0.), (middle + half).min(1.));
    let width = right - left;
    (width > 0.).then(|| {
        div()
            .absolute()
            .top_0()
            .bottom_0()
            .left(relative(left))
            .w(relative(width))
            .overflow_hidden()
            .child(
                div()
                    .absolute()
                    .top_0()
                    .left(relative(-left / width))
                    .w(relative(1. / width))
                    .text_color(color)
                    .child(text),
            )
    })
}
