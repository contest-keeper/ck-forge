//! The parts of the compact window: painted icons, grouped lists, form rows, a switch and a
//! segmented control. They read the colours and sizes of the Modern look from the tokens.

// Icons are one long list of strokes, and a row is one painted piece.
#![allow(clippy::too_many_lines)]

use eframe::egui::{
    self, Align, Color32, CursorIcon, Frame, Layout, Pos2, Rect, Response, Role, Sense, Stroke,
    StrokeKind, Ui, WidgetInfo, pos2, vec2,
};

use crate::theme::{Tokens, Weight, font, tokens};
use crate::widgets;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Refresh,
    Plus,
    Folder,
    Trash,
    Download,
    External,
    Copy,
    Check,
    Back,
    Document,
    Disc,
    Eye,
    Usb,
    SignOut,
    Gear,
    ChevronRight,
    ChevronDown,
    Close,
}

/// Paints an icon about 14 points across, centred on `c`, as a few strokes.
pub fn paint_icon(painter: &egui::Painter, icon: Icon, c: Pos2, color: Color32) {
    let stroke = Stroke::new(1.3, color);
    let line = |a: Vec2, b: Vec2| painter.line_segment([c + a, c + b], stroke);
    let poly = |points: &[Vec2], closed: bool| {
        let points: Vec<Pos2> = points.iter().map(|p| c + *p).collect();
        if closed {
            painter.add(egui::Shape::closed_line(points, stroke));
        } else {
            painter.add(egui::Shape::line(points, stroke));
        }
    };
    let v = |x: f32, y: f32| vec2(x, y);
    match icon {
        Icon::Refresh => {
            painter.add(egui::Shape::line(
                (0..=14_u8)
                    .map(|i| {
                        let angle = -0.5 + f32::from(i) * 0.38;
                        c + vec2(angle.cos(), angle.sin()) * 5.5
                    })
                    .collect(),
                stroke,
            ));
            poly(&[v(3.0, -6.5), v(5.8, -3.2), v(2.0, -2.4)], false);
        }
        Icon::Close => {
            line(v(-4.5, -4.5), v(4.5, 4.5));
            line(v(-4.5, 4.5), v(4.5, -4.5));
        }
        Icon::Plus => {
            line(v(-5.5, 0.0), v(5.5, 0.0));
            line(v(0.0, -5.5), v(0.0, 5.5));
        }
        Icon::Folder => {
            poly(
                &[
                    v(-6.5, -4.5),
                    v(-2.5, -4.5),
                    v(-1.0, -2.8),
                    v(6.5, -2.8),
                    v(6.5, 5.0),
                    v(-6.5, 5.0),
                ],
                true,
            );
        }
        Icon::Trash => {
            line(v(-5.5, -3.5), v(5.5, -3.5));
            poly(
                &[v(-2.0, -3.5), v(-2.0, -6.0), v(2.0, -6.0), v(2.0, -3.5)],
                false,
            );
            poly(
                &[v(-4.0, -3.5), v(-3.5, 6.0), v(3.5, 6.0), v(4.0, -3.5)],
                false,
            );
        }
        Icon::Download => {
            line(v(0.0, -6.0), v(0.0, 3.0));
            poly(&[v(-3.5, -0.5), v(0.0, 3.0), v(3.5, -0.5)], false);
            line(v(-6.0, 6.0), v(6.0, 6.0));
        }
        Icon::External => {
            poly(
                &[
                    v(-1.0, -5.5),
                    v(-5.5, -5.5),
                    v(-5.5, 5.5),
                    v(5.5, 5.5),
                    v(5.5, 1.0),
                ],
                false,
            );
            line(v(0.0, 0.0), v(6.0, -6.0));
            poly(&[v(2.0, -6.0), v(6.0, -6.0), v(6.0, -2.0)], false);
        }
        Icon::Copy => {
            poly(
                &[v(-2.0, -6.0), v(5.5, -6.0), v(5.5, 3.0), v(-2.0, 3.0)],
                true,
            );
            poly(&[v(-5.5, -2.5), v(-5.5, 6.0), v(2.0, 6.0)], false);
        }
        Icon::Check => poly(&[v(-5.0, 0.5), v(-1.5, 4.0), v(5.0, -3.5)], false),
        Icon::Back => poly(&[v(2.5, -5.0), v(-2.5, 0.0), v(2.5, 5.0)], false),
        Icon::ChevronRight => poly(&[v(-2.0, -4.0), v(2.0, 0.0), v(-2.0, 4.0)], false),
        Icon::ChevronDown => poly(&[v(-4.0, -2.0), v(0.0, 2.0), v(4.0, -2.0)], false),
        Icon::Document => {
            poly(
                &[
                    v(-4.5, -6.0),
                    v(2.0, -6.0),
                    v(5.0, -3.0),
                    v(5.0, 6.0),
                    v(-4.5, 6.0),
                ],
                true,
            );
            line(v(-2.0, -1.0), v(2.5, -1.0));
            line(v(-2.0, 2.0), v(2.5, 2.0));
        }
        Icon::Disc => {
            painter.circle_stroke(c, 6.0, stroke);
            painter.circle_filled(c, 1.6, color);
        }
        Icon::Eye => {
            poly(
                &[
                    v(-6.5, 0.0),
                    v(-3.0, -3.5),
                    v(3.0, -3.5),
                    v(6.5, 0.0),
                    v(3.0, 3.5),
                    v(-3.0, 3.5),
                ],
                true,
            );
            painter.circle_filled(c, 1.7, color);
        }
        Icon::Usb => {
            poly(
                &[v(-4.0, -5.0), v(4.0, -5.0), v(4.0, 5.0), v(-4.0, 5.0)],
                true,
            );
            line(v(-1.5, -2.0), v(-1.5, 0.0));
            line(v(1.5, -2.0), v(1.5, 0.0));
        }
        Icon::SignOut => {
            poly(
                &[v(-1.0, -6.0), v(-6.0, -6.0), v(-6.0, 6.0), v(-1.0, 6.0)],
                false,
            );
            line(v(-2.0, 0.0), v(6.0, 0.0));
            poly(&[v(3.0, -3.0), v(6.0, 0.0), v(3.0, 3.0)], false);
        }
        Icon::Gear => {
            painter.circle_stroke(c, 3.0, stroke);
            for i in 0..8_u8 {
                let a = f32::from(i) * std::f32::consts::FRAC_PI_4;
                let d = vec2(a.cos(), a.sin());
                painter.line_segment([c + d * 5.0, c + d * 6.8], stroke);
            }
        }
    }
}

type Vec2 = egui::Vec2;

/// A square button with only an icon, named for screen readers and in a tooltip.
pub fn icon_button(ui: &mut Ui, icon: Icon, label: &str) -> Response {
    let t = tokens(ui.ctx());
    let size = t.s.button_small;
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, ui.is_enabled(), label));
    let enabled = ui.is_enabled();
    if enabled && response.hovered() {
        ui.painter().rect_filled(rect, t.s.radius, t.c.soft);
    }
    let ink = if enabled { t.c.text } else { t.c.disabled };
    paint_icon(ui.painter(), icon, rect.center(), ink);
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            t.s.radius,
            Stroke::new(2.0, t.c.accent),
            StrokeKind::Inside,
        );
    }
    response
        .on_hover_cursor(CursorIcon::PointingHand)
        .on_hover_text(label)
}

/// Icon buttons in one rounded box, as the toolbar of the design has them. Returns the index of
/// the one that was clicked. `from_right` lays the buttons out from the right edge.
pub fn icon_group(ui: &mut Ui, items: &[(Icon, &str, bool)]) -> Option<usize> {
    let t = tokens(ui.ctx());
    let mut clicked = None;
    Frame::new()
        .fill(t.c.panel)
        .stroke(Stroke::new(1.0, t.c.line_strong))
        .corner_radius(t.s.radius)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.horizontal(|ui| {
                for (at, (icon, label, enabled)) in items.iter().enumerate() {
                    let response = ui
                        .add_enabled_ui(*enabled, |ui| icon_button(ui, *icon, label))
                        .inner;
                    if response.clicked() {
                        clicked = Some(at);
                    }
                }
            });
        });
    clicked
}

/// A small heading above a group.
pub fn section_label(ui: &mut Ui, text: &str) {
    let t = tokens(ui.ctx());
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(text)
                .font(font(Weight::Semibold, t.s.hint))
                .color(t.c.muted),
        );
    });
}

/// `section_label` with a note at the right edge.
pub fn section_label_note(ui: &mut Ui, text: &str, note: &str) {
    let t = tokens(ui.ctx());
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.add_space(2.0);
        ui.label(
            egui::RichText::new(text)
                .font(font(Weight::Semibold, t.s.hint))
                .color(t.c.muted),
        );
        info_icon(ui, note);
    });
}

/// The rounded box around a list or a group of form rows. Rows are separated by hairlines drawn
/// by the rows themselves.
pub fn group<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let t = tokens(ui.ctx());
    Frame::new()
        .fill(t.c.panel)
        .stroke(Stroke::new(1.0, t.c.line))
        .corner_radius(t.s.radius_lg)
        .inner_margin(egui::Margin::symmetric(0, 2))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 0.0;
            add(ui)
        })
        .inner
}

/// A hairline between two rows of a group.
pub fn separator(ui: &mut Ui) {
    let t = tokens(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(
        Rect::from_min_max(
            pos2(rect.left() + 12.0, rect.top()),
            pos2(rect.right() - 12.0, rect.bottom()),
        ),
        0.0,
        t.c.line,
    );
}

/// A row of a list: one line of title and one of subtitle, a radio or a tick box at the left when
/// `pick` is given, and `trailing` laid out from the right. Returns the response of the row and
/// what `trailing` returned.
struct Trailing<R> {
    inner: R,
    left: f32,
}

pub struct ListRow<'a> {
    pub title: &'a str,
    pub sub: &'a str,
    pub selected: bool,
    pub pick: Option<Pick>,
    pub icon: Option<Icon>,
    pub dim: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Pick {
    Radio,
    Box,
}

impl<'a> ListRow<'a> {
    pub fn new(title: &'a str, sub: &'a str) -> Self {
        Self {
            title,
            sub,
            selected: false,
            pick: None,
            icon: None,
            dim: false,
        }
    }

    pub fn selected(mut self, on: bool) -> Self {
        self.selected = on;
        self
    }

    pub fn pick(mut self, pick: Pick) -> Self {
        self.pick = Some(pick);
        self
    }

    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    pub fn dim(mut self, dim: bool) -> Self {
        self.dim = dim;
        self
    }

    pub fn show<R>(self, ui: &mut Ui, trailing: impl FnOnce(&mut Ui) -> R) -> (Response, R) {
        let t = tokens(ui.ctx());
        let height = if self.sub.is_empty() { 34.0 } else { 42.0 };
        let (rect, response) =
            ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
        let enabled = ui.is_enabled() && !self.dim;
        response
            .widget_info(|| WidgetInfo::selected(Role::Button, enabled, self.selected, self.title));
        let inner = rect.shrink2(vec2(4.0, 1.0));
        if self.selected {
            ui.painter().rect_filled(inner, t.s.radius, t.c.accent_soft);
        } else if response.hovered() && enabled {
            ui.painter().rect_filled(inner, t.s.radius, t.c.soft);
        }
        let ink = if enabled { t.c.text } else { t.c.disabled };
        let title_ink = if self.selected {
            t.c.selected_text
        } else {
            ink
        };
        let mut left = rect.left() + 14.0;
        let centre = rect.center().y;
        match self.pick {
            Some(Pick::Radio) => {
                let c = pos2(left + 7.0, centre);
                ui.painter().circle_stroke(
                    c,
                    7.0,
                    Stroke::new(
                        1.2,
                        if self.selected {
                            t.c.accent
                        } else {
                            t.c.line_strong
                        },
                    ),
                );
                if self.selected {
                    ui.painter().circle_filled(c, 3.5, t.c.accent);
                }
                left += 24.0;
            }
            Some(Pick::Box) => {
                let box_rect = Rect::from_center_size(pos2(left + 7.0, centre), vec2(14.0, 14.0));
                if self.selected {
                    ui.painter().rect_filled(box_rect, 3.0, t.c.accent);
                    paint_icon(
                        ui.painter(),
                        Icon::Check,
                        box_rect.center(),
                        t.c.accent_text,
                    );
                } else {
                    ui.painter().rect_stroke(
                        box_rect,
                        3.0,
                        Stroke::new(1.2, t.c.line_strong),
                        StrokeKind::Inside,
                    );
                }
                left += 24.0;
            }
            None => {}
        }
        if let Some(icon) = self.icon {
            let tile = Rect::from_center_size(pos2(left + 13.0, centre), vec2(26.0, 26.0));
            ui.painter().rect_filled(tile, t.s.radius, t.c.pushed);
            paint_icon(ui.painter(), icon, tile.center(), t.c.muted);
            left += 36.0;
        }
        // A child that does not move the cursor of the row after it was allocated.
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    pos2(left, rect.top()),
                    pos2(rect.right() - 12.0, rect.bottom()),
                ))
                .layout(Layout::right_to_left(Align::Center)),
        );
        let right = Trailing {
            inner: trailing(&mut child),
            left: child.min_rect().left(),
        };
        let text_right = right.left - 8.0;
        let text_width = (text_right - left).max(40.0);
        let title = ui.painter().layout(
            self.title.to_owned(),
            font(Weight::Semibold, t.s.rem),
            title_ink,
            text_width,
        );
        let sub = (!self.sub.is_empty()).then(|| {
            ui.painter().layout(
                self.sub.to_owned(),
                font(Weight::Regular, t.s.hint),
                if enabled { t.c.muted } else { t.c.disabled },
                text_width,
            )
        });
        let total =
            title.size().y.min(16.0) + sub.as_ref().map_or(0.0, |s| s.size().y.min(15.0) + 1.0);
        let top = centre - total / 2.0;
        let mut y = top;
        let painter = ui.painter().with_clip_rect(Rect::from_min_max(
            pos2(left, rect.top()),
            pos2(text_right, rect.bottom()),
        ));
        let title_height = title.size().y.min(16.0);
        painter.galley(pos2(left, y), title, title_ink);
        y += title_height + 1.0;
        if let Some(sub) = sub {
            painter.galley(pos2(left, y), sub, t.c.muted);
        }
        if response.has_focus() {
            ui.painter().rect_stroke(
                inner,
                t.s.radius,
                Stroke::new(2.0, t.c.accent),
                StrokeKind::Inside,
            );
        }
        (
            response.on_hover_cursor(CursorIcon::PointingHand),
            right.inner,
        )
    }
}

/// A hairline over the full width.
pub fn separator_flush(ui: &mut Ui) {
    let t = tokens(ui.ctx());
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, t.c.line);
}

/// The hairline that separates two rows of a list, between rows only.
pub fn row_line(ui: &mut Ui) {
    separator(ui);
}

/// A form row: the label with a hint under it at the left, the control at the right.
pub fn form_row<R>(
    ui: &mut Ui,
    label: &str,
    hint: &str,
    control: impl FnOnce(&mut Ui, egui::Id) -> R,
) -> R {
    form_row_error(ui, label, hint, None, control)
}

/// `form_row`, where a problem with the value replaces the hint, in red.
pub fn form_row_error<R>(
    ui: &mut Ui,
    label: &str,
    hint: &str,
    error: Option<&str>,
    control: impl FnOnce(&mut Ui, egui::Id) -> R,
) -> R {
    let t = tokens(ui.ctx());
    let width = ui.available_width();
    Frame::new()
        .inner_margin(egui::Margin::symmetric(12, 6))
        .show(ui, |ui| {
            ui.set_width(width - 24.0);
            ui.horizontal_top(|ui| {
                let left = ((width - 24.0) * 0.42).min(330.0);
                let top = ui.cursor().min;
                let label_box = ui.allocate_ui_with_layout(
                    vec2(left, 0.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_width(left);
                        ui.spacing_mut().item_spacing.y = 1.0;
                        // The label is the first widget, so the control can name itself by it.
                        let shown = widgets::paragraph(
                            ui,
                            label,
                            Weight::Semibold,
                            t.s.rem,
                            t.c.text,
                            1.25,
                        );
                        if !hint.is_empty() && error.is_none() {
                            // The hint is a tooltip on a small (i) after the label.
                            let spot = Rect::from_center_size(
                                pos2(shown.rect.right() + 11.0, shown.rect.top() + 8.0),
                                vec2(14.0, 14.0),
                            );
                            ui.put(spot, |ui: &mut Ui| info_icon(ui, hint));
                        }
                        if let Some(error) = error {
                            widgets::paragraph(
                                ui,
                                error,
                                Weight::Semibold,
                                t.s.hint,
                                t.c.danger_text,
                                1.25,
                            );
                        }
                        shown.id
                    },
                );
                let label_id = label_box.inner;
                // The control sits in a box as high as the label: without a fixed box a layout
                // that centres or right-aligns takes all the height there is.
                let height = label_box.response.rect.height().max(t.s.input);
                let room = Rect::from_min_size(
                    pos2(top.x + left + ui.spacing().item_spacing.x, top.y),
                    vec2(ui.available_width(), height),
                );
                let builder = egui::UiBuilder::new()
                    .max_rect(room)
                    .layout(Layout::left_to_right(Align::Center));
                ui.scope_builder(builder, |ui| control(ui, label_id)).inner
            })
            .inner
        })
        .inner
}

/// A row that opens to show more: a chevron, the title, a note at the right edge.
pub fn disclosure_row(ui: &mut Ui, id: &str, title: &str, note: &str, body: impl FnOnce(&mut Ui)) {
    let t = tokens(ui.ctx());
    let key = ui.make_persistent_id(id);
    let open = ui.data(|data| data.get_temp::<bool>(key)).unwrap_or(false);
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, open, title));
    if response.hovered() {
        ui.painter().rect_filled(rect, t.s.radius, t.c.soft);
    }
    paint_icon(
        ui.painter(),
        if open {
            Icon::ChevronDown
        } else {
            Icon::ChevronRight
        },
        pos2(rect.left() + 20.0, rect.center().y),
        t.c.muted,
    );
    ui.painter().text(
        pos2(rect.left() + 40.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        font(Weight::Semibold, t.s.rem),
        t.c.text,
    );
    ui.painter().text(
        pos2(rect.right() - 12.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        note,
        font(Weight::Regular, t.s.hint),
        t.c.muted,
    );
    if response.clicked() {
        ui.data_mut(|data| data.insert_temp(key, !open));
    }
    if open {
        Frame::new()
            .inner_margin(egui::Margin {
                left: 40,
                right: 12,
                top: 0,
                bottom: 8,
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                body(ui);
            });
    }
    response.on_hover_cursor(CursorIcon::PointingHand);
}

/// An on/off switch.
pub fn switch(ui: &mut Ui, on: &mut bool, label: &str) -> Response {
    let t = tokens(ui.ctx());
    let enabled = ui.is_enabled();
    let (rect, mut response) = ui.allocate_exact_size(vec2(34.0, 20.0), Sense::click());
    if response.clicked() {
        *on = !*on;
        response.mark_changed();
    }
    let value = *on;
    response.widget_info(|| WidgetInfo::selected(Role::Switch, enabled, value, label));
    let track = if value { t.c.accent } else { t.c.line_strong };
    let track = if enabled {
        track
    } else {
        track.gamma_multiply(0.5)
    };
    ui.painter().rect_filled(rect, 10.0, track);
    let knob = pos2(
        if value {
            rect.right() - 10.0
        } else {
            rect.left() + 10.0
        },
        rect.center().y,
    );
    ui.painter().circle_filled(knob, 8.0, Color32::WHITE);
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect.expand(2.0),
            12.0,
            Stroke::new(2.0, t.c.accent),
            StrokeKind::Inside,
        );
    }
    response.on_hover_cursor(CursorIcon::PointingHand)
}

/// A segmented control: one of a few short choices side by side.
pub fn segmented<T: Copy + PartialEq>(ui: &mut Ui, value: &mut T, options: &[(T, &str)]) -> bool {
    let t = tokens(ui.ctx());
    let mut changed = false;
    Frame::new()
        .fill(t.c.pushed)
        .corner_radius(t.s.radius)
        .inner_margin(2)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            ui.horizontal(|ui| {
                for (option, label) in options {
                    let on = *value == *option;
                    let galley = ui.painter().layout_no_wrap(
                        (*label).to_owned(),
                        font(
                            if on {
                                Weight::Semibold
                            } else {
                                Weight::Regular
                            },
                            t.s.rem,
                        ),
                        t.c.text,
                    );
                    let size = vec2(galley.size().x + 24.0, t.s.button_small - 4.0);
                    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
                    response
                        .widget_info(|| WidgetInfo::selected(Role::RadioButton, true, on, *label));
                    if on {
                        ui.painter().rect_filled(rect, t.s.radius - 1, t.c.panel);
                    }
                    ui.painter()
                        .galley(rect.center() - galley.size() / 2.0, galley, t.c.text);
                    if response.clicked() && !on {
                        *value = *option;
                        changed = true;
                    }
                    response.on_hover_cursor(CursorIcon::PointingHand);
                }
            });
        });
    changed
}

/// The round avatar with two letters.
pub fn avatar(
    painter: &egui::Painter,
    t: &Tokens,
    c: Pos2,
    radius: f32,
    initials: &str,
    signed_in: bool,
) {
    painter.circle_filled(c, radius, if signed_in { t.c.text } else { t.c.pushed });
    painter.text(
        c,
        egui::Align2::CENTER_CENTER,
        initials,
        font(Weight::Bold, 10.0),
        if signed_in { t.c.panel } else { t.c.muted },
    );
}

/// A small (i) that shows `text` as a tooltip.
pub fn info_icon(ui: &mut Ui, text: &str) -> Response {
    let t = tokens(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(14.0, 14.0), Sense::hover());
    let ink = if response.hovered() {
        t.c.accent
    } else {
        t.c.muted
    };
    ui.painter()
        .circle_stroke(rect.center(), 6.0, Stroke::new(1.0, ink));
    ui.painter().text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        "i",
        font(Weight::Semibold, 9.0),
        ink,
    );
    response.on_hover_text(text)
}
