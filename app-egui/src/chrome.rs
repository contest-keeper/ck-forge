//! The window frame. On Windows the app draws its own 36 px strip with minimize, maximize and
//! close (the system frame is off); on macOS the system's traffic lights float over the top-left
//! of the sidebar; on Linux the system frame stays. One switch, [`controls`], decides.

use eframe::egui::{
    self, Color32, CursorIcon, Frame, Margin, Panel, Pos2, Rect, ResizeDirection, Sense, Stroke,
    Ui, ViewportBuilder, ViewportCommand, pos2, vec2,
};

use crate::i18n::tr;
use crate::theme::Tokens;

/// Height of the strip on Windows and of the space above the sidebar on macOS.
pub const STRIP: f32 = 36.0;
/// Height kept free above the first sidebar group, under the macOS traffic lights.
pub const MAC_SPACER: f32 = 30.0;
/// How far from the window edge a press starts a resize on the borderless window.
const EDGE: f32 = 6.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Controls {
    /// The system frame.
    System,
    /// Windows: the app draws the strip.
    Strip,
    /// macOS: the system buttons float over the content.
    Floating,
}

/// The one switch: set `CK_SYSTEM_FRAME=1` to fall back to the system frame on any platform.
pub fn controls() -> Controls {
    if std::env::var_os("CK_SYSTEM_FRAME").is_some() {
        Controls::System
    } else if cfg!(windows) {
        Controls::Strip
    } else if cfg!(target_os = "macos") {
        Controls::Floating
    } else {
        Controls::System
    }
}

pub fn configure(viewport: ViewportBuilder) -> ViewportBuilder {
    match controls() {
        Controls::System => viewport,
        Controls::Strip => viewport.with_decorations(false),
        Controls::Floating => viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false),
    }
}

/// Which edge or corner of `window` a press at `at` would drag, if any.
pub fn resize_edge(at: Pos2, window: Rect) -> Option<ResizeDirection> {
    if !window.contains(at) {
        return None;
    }
    let west = at.x < window.left() + EDGE;
    let east = at.x > window.right() - EDGE;
    let north = at.y < window.top() + EDGE;
    let south = at.y > window.bottom() - EDGE;
    Some(match (north, south, west, east) {
        (true, _, true, _) => ResizeDirection::NorthWest,
        (true, _, _, true) => ResizeDirection::NorthEast,
        (_, true, true, _) => ResizeDirection::SouthWest,
        (_, true, _, true) => ResizeDirection::SouthEast,
        (true, ..) => ResizeDirection::North,
        (_, true, ..) => ResizeDirection::South,
        (_, _, true, _) => ResizeDirection::West,
        (_, _, _, true) => ResizeDirection::East,
        _ => return None,
    })
}

fn cursor(direction: ResizeDirection) -> CursorIcon {
    match direction {
        ResizeDirection::North | ResizeDirection::South => CursorIcon::ResizeVertical,
        ResizeDirection::East | ResizeDirection::West => CursorIcon::ResizeHorizontal,
        ResizeDirection::NorthWest | ResizeDirection::SouthEast => CursorIcon::ResizeNwSe,
        ResizeDirection::NorthEast | ResizeDirection::SouthWest => CursorIcon::ResizeNeSw,
    }
}

/// The borderless window has no system border, so its edges resize it here.
pub fn edge_resize(ctx: &egui::Context) {
    let (maximized, fullscreen) = ctx.input(|i| {
        let v = i.viewport();
        (v.maximized.unwrap_or(false), v.fullscreen.unwrap_or(false))
    });
    if maximized || fullscreen {
        return;
    }
    let Some(at) = ctx.input(|i| i.pointer.hover_pos()) else {
        return;
    };
    if let Some(direction) = resize_edge(at, ctx.content_rect()) {
        ctx.set_cursor_icon(cursor(direction));
        if ctx.input(|i| i.pointer.primary_pressed()) {
            ctx.send_viewport_cmd(ViewportCommand::BeginResize(direction));
        }
    }
}

/// Moves the window while the pointer drags here; a double click maximizes or restores it.
pub fn drag_area(ui: &Ui, response: &egui::Response) {
    let ctx = ui.ctx();
    if response.double_clicked() {
        let maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
    } else if response.drag_started() {
        ctx.send_viewport_cmd(ViewportCommand::StartDrag);
    }
}

#[derive(Clone, Copy)]
enum Button {
    Minimize,
    Maximize,
    Close,
}

/// The strip of Windows: empty and draggable, with the three buttons at the right.
pub fn strip(ui: &mut Ui, t: &Tokens, side_width: f32) {
    Panel::top("window-strip")
        .exact_size(STRIP)
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().fill(t.c.bg).inner_margin(Margin::ZERO))
        .show(ui, |ui| {
            let full = ui.max_rect();
            ui.painter().rect_filled(
                Rect::from_min_size(full.min, vec2(side_width, STRIP)),
                0.0,
                t.c.side_bg,
            );
            let drag = ui.interact(full, ui.scope_id().with("drag"), Sense::click_and_drag());
            drag_area(ui, &drag);
            let maximized = ui.ctx().input(|i| i.viewport().maximized.unwrap_or(false));
            for (from_right, button) in [
                (3.0, Button::Minimize),
                (2.0, Button::Maximize),
                (1.0, Button::Close),
            ] {
                let rect = Rect::from_min_size(
                    pos2(full.right() - 46.0 * from_right, full.top()),
                    vec2(46.0, STRIP),
                );
                let (id, label) = match button {
                    Button::Minimize => ("Minimize", tr("chrome.minimize")),
                    Button::Maximize if maximized => ("Restore", tr("chrome.restore")),
                    Button::Maximize => ("Maximize", tr("chrome.maximize")),
                    Button::Close => ("Close", tr("common.close")),
                };
                let response = ui.interact(rect, ui.scope_id().with(id), Sense::click());
                response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
                let red = matches!(button, Button::Close) && response.hovered();
                if red {
                    ui.painter()
                        .rect_filled(rect, 0.0, Color32::from_rgb(0xe8, 0x11, 0x23));
                } else if response.hovered() {
                    ui.painter().rect_filled(rect, 0.0, t.c.soft);
                }
                let ink = if red { Color32::WHITE } else { t.c.text };
                glyph(ui, rect.center(), button, maximized, ink);
                if response.on_hover_text(label).clicked() {
                    let ctx = ui.ctx();
                    match button {
                        Button::Minimize => ctx.send_viewport_cmd(ViewportCommand::Minimized(true)),
                        Button::Maximize => {
                            ctx.send_viewport_cmd(ViewportCommand::Maximized(!maximized));
                        }
                        Button::Close => ctx.send_viewport_cmd(ViewportCommand::Close),
                    }
                }
            }
        });
}

fn glyph(ui: &Ui, c: Pos2, button: Button, maximized: bool, ink: Color32) {
    let stroke = Stroke::new(1.0, ink);
    let p = ui.painter();
    match button {
        Button::Minimize => {
            p.line_segment([c + vec2(-5.0, 0.0), c + vec2(5.0, 0.0)], stroke);
        }
        Button::Maximize if maximized => {
            p.rect_stroke(
                Rect::from_min_size(c + vec2(-5.0, -2.0), vec2(7.0, 7.0)),
                0.0,
                stroke,
                egui::StrokeKind::Middle,
            );
            p.line_segment([c + vec2(-2.0, -5.0), c + vec2(5.0, -5.0)], stroke);
            p.line_segment([c + vec2(5.0, -5.0), c + vec2(5.0, 2.0)], stroke);
        }
        Button::Maximize => {
            p.rect_stroke(
                Rect::from_center_size(c, vec2(10.0, 10.0)),
                0.0,
                stroke,
                egui::StrokeKind::Middle,
            );
        }
        Button::Close => {
            p.line_segment([c + vec2(-5.0, -5.0), c + vec2(5.0, 5.0)], stroke);
            p.line_segment([c + vec2(-5.0, 5.0), c + vec2(5.0, -5.0)], stroke);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edges_and_corners_pick_the_resize_direction() {
        let window = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 700.0));
        let at = |x, y| resize_edge(pos2(x, y), window);
        assert_eq!(at(500.0, 350.0), None);
        assert_eq!(at(2.0, 350.0), Some(ResizeDirection::West));
        assert_eq!(at(998.0, 350.0), Some(ResizeDirection::East));
        assert_eq!(at(500.0, 2.0), Some(ResizeDirection::North));
        assert_eq!(at(500.0, 698.0), Some(ResizeDirection::South));
        assert_eq!(at(2.0, 2.0), Some(ResizeDirection::NorthWest));
        assert_eq!(at(998.0, 698.0), Some(ResizeDirection::SouthEast));
        assert_eq!(at(-5.0, 350.0), None);
    }
}
