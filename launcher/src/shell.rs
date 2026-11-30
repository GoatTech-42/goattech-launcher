//! The launcher's frame in the night look (docs/design-system.md, "Night"): the sidebar's plate
//! and rows, and the top bar's tabs, icon buttons and account chip. The sky shows between them;
//! only the sidebar and the selected or hovered parts are plates.
use crate::plate::{alpha, cut};
use crate::theme::{self, night, Step, Theme};
use crate::{hover_fade, keyboard, track_hover};
use gpui::{div, prelude::*, px, rgb, Div, FontWeight, Hsla, SharedString, Stateful};

/// A night colour as GPUI's.
pub fn c(color: u32) -> Hsla {
    rgb(color).into()
}

/// Text in one of the night's type steps (`night::TYPE`), at its own weight.
pub fn text(step: Step, color: Hsla) -> Div {
    div()
        .font_family(if step.px >= night::DISPLAY.px {
            theme::DISPLAY_FONT
        } else {
            theme::FONT
        })
        .font_weight(FontWeight(step.weight as f32))
        // The window's UI scale (theme::ui_scale) grows the step above 1028x780; the
        // family branch above compares the unscaled size, which no step crosses.
        .text_size(px(theme::step_px(step)))
        .line_height(px(theme::step_line_px(step)))
        .text_color(color)
}

/// The sidebar's ground: `card` at its opacity from the top of the window to the bottom, with a
/// 1 px stroke on its right edge. Square: it meets the window's edges.
pub fn sidebar_plate(t: &Theme) -> Div {
    let n = t.night;
    div()
        .bg(alpha(n.card, n.card_alpha))
        .border_r_1()
        .border_color(alpha(n.stroke, n.stroke_alpha))
}

/// A plate behind a selected row or tab: `card_hi`, its corners cut in `steps` pixel steps.
fn selected(steps: usize, t: &Theme) -> Div {
    let n = t.night;
    cut(
        night::PIXEL_CORNER,
        steps,
        Some(alpha(n.card_hi, n.card_hi_alpha)),
        Some((alpha(n.stroke, n.stroke_alpha * 1.5), 1.)),
    )
    .absolute()
    .top_0()
    .left_0()
    .size_full()
}

/// The same shape, fading in while the pointer is over `id`, at half the selected plate's
/// opacity.
fn hovered(id: &SharedString, steps: usize, t: &Theme) -> gpui::AnyElement {
    let n = t.night;
    let layer = move || {
        cut(
            night::PIXEL_CORNER,
            steps,
            Some(alpha(n.card_hi, n.card_hi_alpha * 0.5)),
            None,
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    };
    hover_fade(id, layer, |d, a| d.opacity(a))
}

/// A sidebar row (an instance, a server): its picture and two lines go in as children. The
/// selected one sits on a plate cut in two steps; the others get one while hovered.
pub fn row(id: impl Into<SharedString>, selected_now: bool, t: &Theme) -> Stateful<Div> {
    let id = id.into();
    let d = div()
        .id(id.clone())
        .relative()
        .flex()
        .items_center()
        .gap(px(theme::chrome(12.)))
        .h(px(theme::chrome(52.)))
        .px(px(theme::chrome(8.)))
        .cursor_pointer();
    let d = if selected_now {
        d.child(selected(2, t))
    } else {
        d.child(hovered(&id, 2, t))
    };
    keyboard(track_hover(d, id), t)
}

/// A heading over a group of rows ("Instances", a group's name, "Servers"), with room for a
/// button on its right.
/// Kit member for in-progress pages; clippy sees no caller yet.
#[allow(dead_code)]
pub fn heading(label: impl Into<SharedString>, t: &Theme) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .h(px(theme::chrome(32.)))
        .px(px(theme::chrome(8.)))
        .mt(px(theme::chrome(8.)))
        .child(
            text(night::CAPTION, c(t.night.muted))
                .font_weight(FontWeight::SEMIBOLD)
                .child(label.into()),
        )
}

/// A page's tab in the top bar: its name, on a plate cut in one step while it is the page shown.
pub fn tab(id: impl Into<SharedString>, label: &str, active: bool, t: &Theme) -> Stateful<Div> {
    let id = id.into();
    let n = t.night;
    let d = div()
        .id(id.clone())
        .relative()
        .flex()
        .items_center()
        .h(px(theme::chrome(32.)))
        .px(px(theme::chrome(14.)))
        .cursor_pointer();
    let d = if active {
        d.child(selected(1, t))
    } else {
        d.child(hovered(&id, 1, t))
    };
    keyboard(
        track_hover(
            d.child(
                text(night::UI, c(if active { n.ink } else { n.ink_soft }))
                    .relative()
                    .child(label.to_string()),
            ),
            id,
        ),
        t,
    )
}

/// A page in the sidebar's nav (concept shell): its icon and name, 34 high. The current page
/// sits on a plate in full ink; the rest stay in the faint step until hovered.
/// Kit member for in-progress pages; clippy sees no caller yet.
#[allow(dead_code)]
pub fn nav_item(
    id: impl Into<SharedString>,
    icon: &'static str,
    label: String,
    active: bool,
    t: &Theme,
) -> Stateful<Div> {
    let id = id.into();
    let n = t.night;
    let color = c(if active { n.ink } else { n.muted });
    let d = div()
        .id(id.clone())
        .relative()
        .flex()
        .items_center()
        .gap(px(theme::chrome(10.)))
        .h(px(theme::chrome(34.)))
        .px(px(theme::chrome(10.)))
        .cursor_pointer();
    let d = if active {
        d.child(selected(1, t))
    } else {
        d.child(hovered(&id, 1, t))
    };
    keyboard(
        track_hover(
            d.child(
                div()
                    .relative()
                    .flex_none()
                    .child(crate::blocks::chrome_icon(icon, 16., color)),
            )
            .child(
                text(night::UI, color)
                    .font_family(crate::theme::PIXEL)
                    .relative()
                    .child(label),
            ),
            id,
        ),
        t,
    )
}

/// A stop on the slim icon rail (the concept's NoRisk-style rail): the icon over its pixel
/// label in a square; the active page is a white square with a chunky bottom lip.
pub fn rail_item(
    id: impl Into<SharedString>,
    icon: &'static str,
    label: String,
    active: bool,
    t: &Theme,
) -> Stateful<Div> {
    let id = id.into();
    let n = t.night;
    let fg = if active { n.page } else { n.muted };
    let mut d = div()
        .id(id.clone())
        .relative()
        .flex()
        .flex_none()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(theme::chrome(3.)))
        .w(px(theme::chrome(64.)))
        // Two-line labels ("patch notes") at the 12 px step need 20+3+2x14 = 51, plus the
        // active item's 4 px bottom border: 56 clears 55.
        .h(px(theme::chrome(56.)))
        .cursor_pointer();
    if active {
        d = d.bg(c(n.ink)).border_b_4().border_color(c(n.muted));
    } else {
        d = d.child(hovered(&id, 1, t));
    }
    keyboard(
        track_hover(
            d.child(
                div()
                    .relative()
                    .flex_none()
                    .child(crate::blocks::chrome_icon(icon, 20., c(fg))),
            )
            .child(
                text(night::CAPTION, c(fg))
                    .font_family(crate::theme::PIXEL)
                    .text_size(px(theme::chrome(12.)))
                    .line_height(px(theme::chrome(14.)))
                    .relative()
                    .child(label),
            ),
            id,
        ),
        t,
    )
}

/// Vertical chrome at short window heights: interpolates linearly from `compact` at the
/// 960x600 minimum window (600 pt) to `normal` at 720 pt, and stays `normal` above, so
/// pages keep their exact tall-window layout while short windows reclaim space. Continuous
/// in height everywhere: no jump at 720.
pub fn compact_v(viewport_h: f32, compact: f32, normal: f32) -> f32 {
    compact + (normal - compact) * ((viewport_h - 600.) / 120.).clamp(0., 1.)
}

/// A small fact chip on a card (concept Home): raised ground, pill, an 11px muted label.
pub fn chip_tag(label: impl Into<SharedString>, t: &Theme) -> Div {
    let n = t.night;
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(theme::chrome(22.)))
        .px(px(theme::chrome(9.)))
        .rounded(px(11.))
        .bg(alpha(n.card_hi, n.card_hi_alpha))
        .child(text(night::CAPTION, c(n.muted)).child(label.into()))
}

/// A square button with one icon (Settings, the sidebar's `+`), cut in one step.
/// Kit member for in-progress pages; clippy sees no caller yet.
#[allow(dead_code)]
pub fn icon_button(
    id: impl Into<SharedString>,
    icon: &'static str,
    size: f32,
    active: bool,
    t: &Theme,
) -> Stateful<Div> {
    let id = id.into();
    let n = t.night;
    let d = div()
        .id(id.clone())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .cursor_pointer();
    let d = if active {
        d.child(selected(1, t))
    } else {
        d.child(hovered(&id, 1, t))
    };
    keyboard(
        track_hover(
            d.child(div().relative().child(crate::blocks::icon(
                icon,
                (size * 0.5).round(),
                c(if active { n.ink } else { n.ink_soft }),
            ))),
            id,
        ),
        t,
    )
}

/// The account chip's plate: `card` cut in one step with its stroke, for the picture and two
/// lines that go in as children.
/// Kit member for in-progress pages; clippy sees no caller yet.
#[allow(dead_code)]
pub fn chip(id: impl Into<SharedString>, t: &Theme) -> Stateful<Div> {
    let id = id.into();
    let n = t.night;
    let d = div()
        .id(id.clone())
        .relative()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(theme::chrome(10.)))
        .h(px(theme::chrome(40.)))
        .pl(px(theme::chrome(6.)))
        .pr(px(theme::chrome(12.)))
        .cursor_pointer()
        .child(
            cut(
                night::PIXEL_CORNER,
                1,
                Some(alpha(n.card, n.card_alpha)),
                Some((alpha(n.stroke, n.stroke_alpha), 1.)),
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full(),
        )
        .child(hovered(&id, 1, t));
    keyboard(track_hover(d, id), t)
}

/// What a night button is: the one main action (accent, cut in one step), a raised one
/// (`card_hi`), or only its label until the pointer is over it.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Main,
    Raised,
    Quiet,
}

/// A night button, its label in the UI step: [`Action::Main`] is [`night::PLAY`] tall, the others
/// [`theme::CONTROL`] and round at [`night::RADIUS_CONTROL`]. Icons and the label go in as
/// children.
pub fn action(id: impl Into<SharedString>, kind: Action, t: &Theme) -> Stateful<Div> {
    let id = id.into();
    let n = t.night;
    let d = div()
        .id(id.clone())
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(10.))
        .px(px(16.))
        .font_family(theme::FONT)
        .font_weight(FontWeight::MEDIUM)
        .text_size(px(theme::step_px(night::UI)))
        .cursor_pointer();
    let fill = |d: Div| d.absolute().top_0().left_0().size_full();
    let round = move || fill(div()).rounded(px(night::RADIUS_CONTROL));
    let d = match kind {
        Action::Main => d
            .h(px(theme::play()))
            .px(px(28.))
            .font_family(theme::PIXEL)
            .text_size(px(theme::pixel_px(theme::step_px(night::TITLE))))
            .font_weight(FontWeight::BOLD)
            .text_color(c(n.on_accent))
            .child(fill(cut(
                night::PIXEL_CORNER,
                1,
                Some(alpha(n.accent, 1.)),
                None,
            )))
            .child(hover_fade(
                &id,
                move || {
                    fill(cut(
                        night::PIXEL_CORNER,
                        1,
                        Some(alpha(n.on_accent, 0.12)),
                        None,
                    ))
                },
                |d, a| d.opacity(a),
            )),
        Action::Raised => d
            .h(px(theme::control()))
            .rounded(px(night::RADIUS_CONTROL))
            .bg(alpha(n.card_hi, n.card_hi_alpha))
            .border_1()
            .border_color(alpha(n.stroke, n.stroke_alpha))
            .text_color(c(n.ink))
            .child(hover_fade(&id, round, move |d, a| {
                d.bg(alpha(n.ink, 0.06 * a))
            })),
        Action::Quiet => d
            .h(px(theme::control()))
            .rounded(px(night::RADIUS_CONTROL))
            .text_color(c(n.ink_soft))
            .child(hover_fade(&id, round, move |d, a| {
                d.bg(alpha(n.card_hi, n.card_hi_alpha * 0.5 * a))
            })),
    };
    keyboard(track_hover(d, id), t).active(|s| s.opacity(theme::PRESSED))
}

/// An action with scaled spacing. Home keeps the original `action` spacing.
pub fn spaced_action(id: impl Into<SharedString>, kind: Action, t: &Theme) -> Stateful<Div> {
    action(id, kind, t)
        .gap(px(theme::chrome(10.)))
        .px(px(theme::chrome(if matches!(kind, Action::Main) {
            28.
        } else {
            16.
        })))
}

/// A label for an [`action`], over its hover layer.
pub fn label(text_: impl Into<SharedString>) -> Div {
    div().relative().child(text_.into())
}
