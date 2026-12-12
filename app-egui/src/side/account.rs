//! The account button at the foot of the Modern sidebar and the menu it opens, as in the design:
//! an avatar, a name and a line under it, and a menu with the update, Settings and sign in or out.

use eframe::egui::accesskit::Role;
use eframe::egui::{
    self, Align2, Area, Color32, Frame, Id, Key, Margin, Order, Pos2, Rect, Sense, Shadow, Stroke,
    StrokeKind, Ui, WidgetInfo, pos2, vec2,
};

use super::{hub_sign_in, settings, update_prompt};
use crate::state::AppState;
use crate::theme::{Tokens, Weight, font};

/// The icons of the menu rows, painted as a few lines each.
#[derive(Clone, Copy)]
enum Icon {
    Download,
    Palette,
    SignOut,
    SignIn,
}

pub fn show(
    ui: &mut Ui,
    t: &Tokens,
    hub: &mut hub_sign_in::Screen,
    settings: &mut settings::Panel,
    update: &mut update_prompt::Banner,
    state: &mut AppState,
) {
    ui.set_width(ui.available_width());
    // The code and the answers of a sign-in stay visible above the button.
    hub.activity(ui);
    let account = hub.account();
    let update_waiting = update.waiting_offer();
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click());
    response.widget_info(|| {
        WidgetInfo::labeled(Role::Button, true, format!("Account: {}", account.title))
    });
    let open_id = Id::unique("account-menu-open");
    let mut open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
    if response.clicked() {
        open = !open;
    }
    if open || response.hovered() {
        ui.painter().rect_filled(rect, t.s.radius, t.c.soft);
    }
    paint_button(ui, t, rect, &account, update_waiting);
    chevron_up(ui, pos2(rect.right() - 14.0, rect.center().y), t.c.muted);
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            t.s.radius,
            Stroke::new(2.0, t.c.accent),
            StrokeKind::Inside,
        );
    }
    if open {
        let menu = Area::new(Id::unique("account-menu"))
            .order(Order::Foreground)
            .pivot(Align2::LEFT_BOTTOM)
            .fixed_pos(rect.left_top() - vec2(0.0, 6.0))
            .show(ui.ctx(), |ui| {
                menu_contents(
                    ui,
                    t,
                    &account,
                    update_waiting,
                    hub,
                    settings,
                    update,
                    state,
                    rect,
                )
            });
        let menu_rect = menu.response.rect;
        let acted = menu.inner;
        let outside = ui.input(|input| {
            input.events.iter().any(|event| {
                matches!(event, egui::Event::PointerButton { pos, pressed: true, .. }
                    if !menu_rect.contains(*pos) && !rect.contains(*pos))
            })
        });
        if acted || outside || ui.input(|input| input.key_pressed(Key::Escape)) {
            open = false;
        }
    }
    ui.data_mut(|d| d.insert_temp(open_id, open));
    // The settings panel opens above the button, as the classic Settings button's does.
    settings.show_above(ui, state, rect);
}

/// The avatar, the two lines and, for a waiting update, the badge on the avatar.
fn paint_button(
    ui: &Ui,
    t: &Tokens,
    rect: Rect,
    account: &hub_sign_in::Account,
    update_waiting: bool,
) {
    let avatar = pos2(rect.left() + 22.0, rect.center().y);
    ui.painter().circle_filled(
        avatar,
        14.0,
        if account.signed_in {
            t.c.accent
        } else {
            t.c.pushed
        },
    );
    ui.painter().text(
        avatar,
        Align2::CENTER_CENTER,
        &account.initials,
        font(Weight::Bold, 11.0),
        if account.signed_in {
            t.c.accent_text
        } else {
            t.c.muted
        },
    );
    if update_waiting {
        let badge = avatar + vec2(10.0, -10.0);
        ui.painter().circle_filled(badge, 7.0, t.c.accent_soft);
        ui.painter().text(
            badge,
            Align2::CENTER_CENTER,
            "1",
            font(Weight::Bold, 9.0),
            t.c.selected_text,
        );
    }
    ui.painter().text(
        pos2(rect.left() + 44.0, rect.center().y - 8.0),
        Align2::LEFT_CENTER,
        &account.title,
        font(Weight::Semibold, 13.5),
        t.c.text,
    );
    ui.painter().text(
        pos2(rect.left() + 44.0, rect.center().y + 9.0),
        Align2::LEFT_CENTER,
        &account.subtitle,
        font(Weight::Regular, 12.0),
        t.c.muted,
    );
}

/// The menu. True once something was chosen, which closes it.
#[allow(clippy::too_many_arguments)]
fn menu_contents(
    ui: &mut Ui,
    t: &Tokens,
    account: &hub_sign_in::Account,
    update_waiting: bool,
    hub: &mut hub_sign_in::Screen,
    settings: &mut settings::Panel,
    update: &mut update_prompt::Banner,
    state: &AppState,
    button: Rect,
) -> bool {
    let mut acted = false;
    let frame = Frame::new()
        .fill(t.c.panel)
        .stroke(Stroke::new(1.0, t.c.line))
        .corner_radius(t.s.radius_lg)
        .inner_margin(Margin::symmetric(6, 6))
        .shadow(Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(60),
        });
    frame.show(ui, |ui| {
        ui.set_width(button.width() - 12.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        if account.signed_in {
            ui.add_space(4.0);
            let pad = |ui: &mut Ui, text: &str, weight, size, color| {
                let galley =
                    ui.painter()
                        .layout_no_wrap(text.to_owned(), font(weight, size), color);
                let (rect, _) = ui.allocate_exact_size(
                    vec2(ui.available_width(), galley.size().y + 2.0),
                    Sense::hover(),
                );
                ui.painter()
                    .galley(rect.left_top() + vec2(10.0, 1.0), galley, color);
            };
            pad(ui, &account.title, Weight::Semibold, 14.0, t.c.text);
            pad(ui, &account.subtitle, Weight::Regular, 12.5, t.c.muted);
            ui.add_space(4.0);
            let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
            ui.painter().rect_filled(line, 0.0, t.c.line);
            ui.add_space(2.0);
        }
        if update_waiting && row(ui, t, Icon::Download, "Update available").clicked() {
            update.reopen();
            acted = true;
        }
        if row(ui, t, Icon::Palette, "Settings").clicked() {
            settings.open = true;
            acted = true;
        }
        if account.signed_in {
            let ask = Id::unique("account-sign-out-ask");
            let asking = ui.data(|d| d.get_temp::<bool>(ask)).unwrap_or(false);
            if asking {
                // One stray press must not end the session: ask first.
                let text = ui.painter().layout_no_wrap(
                    "Sign out of the Hub?".to_owned(),
                    font(Weight::Regular, 12.5),
                    t.c.muted,
                );
                let (r, _) = ui.allocate_exact_size(
                    vec2(ui.available_width(), text.size().y + 4.0),
                    Sense::hover(),
                );
                ui.painter()
                    .galley(r.left_top() + vec2(10.0, 2.0), text, t.c.muted);
                ui.horizontal(|ui| {
                    ui.add_space(6.0);
                    if crate::widgets::Btn::new("Sign out")
                        .small()
                        .danger()
                        .show(ui)
                        .clicked()
                    {
                        ui.data_mut(|d| d.insert_temp(ask, false));
                        hub.end_session();
                        acted = true;
                    }
                    if crate::widgets::Btn::new("Cancel")
                        .small()
                        .show(ui)
                        .clicked()
                    {
                        ui.data_mut(|d| d.insert_temp(ask, false));
                    }
                });
            } else if row(ui, t, Icon::SignOut, "Sign out").clicked() {
                ui.data_mut(|d| d.insert_temp(ask, true));
            }
        } else if row(ui, t, Icon::SignIn, "Sign in").clicked() {
            hub.begin_sign_in(ui.ctx(), state);
            acted = true;
        }
    });
    acted
}

/// "Update available", above the Retire item of the sidebar, while an update was put off.
pub fn update_row(ui: &mut Ui, t: &Tokens) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Update available"));
    let fill = if response.hovered() {
        t.c.accent
    } else {
        t.c.accent_soft
    };
    let ink = if response.hovered() {
        t.c.accent_text
    } else {
        t.c.selected_text
    };
    ui.painter().rect_filled(rect, t.s.radius, fill);
    paint_icon(
        ui,
        Icon::Download,
        pos2(rect.left() + 20.0, rect.center().y),
        ink,
    );
    ui.painter().text(
        pos2(rect.left() + 40.0, rect.center().y),
        Align2::LEFT_CENTER,
        "Update available",
        font(Weight::Semibold, 14.0),
        ink,
    );
    if response.has_focus() {
        // On the accent fill of a hovered row an accent outline would vanish.
        let ring = if response.hovered() {
            t.c.text
        } else {
            t.c.accent
        };
        ui.painter()
            .rect_stroke(rect, t.s.radius, Stroke::new(2.0, ring), StrokeKind::Inside);
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// One row of the menu: an icon and a label, 32 points high.
fn row(ui: &mut Ui, t: &Tokens, icon: Icon, label: &str) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click());
    response.widget_info(|| WidgetInfo::labeled(Role::Button, true, label));
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(rect, t.s.radius, t.c.soft);
    }
    paint_icon(
        ui,
        icon,
        pos2(rect.left() + 18.0, rect.center().y),
        t.c.text,
    );
    ui.painter().text(
        pos2(rect.left() + 36.0, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        font(Weight::Regular, 14.0),
        t.c.text,
    );
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn chevron_up(ui: &Ui, c: Pos2, color: Color32) {
    ui.painter().add(egui::Shape::line(
        vec![c + vec2(-4.0, 2.0), c + vec2(0.0, -2.0), c + vec2(4.0, 2.0)],
        Stroke::new(1.5, color),
    ));
}

fn paint_icon(ui: &Ui, icon: Icon, c: Pos2, color: Color32) {
    let stroke = Stroke::new(1.5, color);
    let painter = ui.painter();
    let line = |a: Pos2, b: Pos2| painter.line_segment([a, b], stroke);
    match icon {
        Icon::Download => {
            line(c + vec2(0.0, -6.0), c + vec2(0.0, 3.0));
            line(c + vec2(-4.0, -1.0), c + vec2(0.0, 3.0));
            line(c + vec2(4.0, -1.0), c + vec2(0.0, 3.0));
            line(c + vec2(-6.0, 6.0), c + vec2(6.0, 6.0));
        }
        Icon::Palette => {
            painter.circle_stroke(c, 7.0, stroke);
            for d in [vec2(-3.0, -2.5), vec2(1.0, -3.5), vec2(3.5, 0.5)] {
                painter.circle_filled(c + d, 1.2, color);
            }
        }
        Icon::SignOut => {
            line(c + vec2(-6.0, -6.0), c + vec2(-6.0, 6.0));
            line(c + vec2(-6.0, -6.0), c + vec2(-1.0, -6.0));
            line(c + vec2(-6.0, 6.0), c + vec2(-1.0, 6.0));
            line(c + vec2(-2.0, 0.0), c + vec2(6.0, 0.0));
            line(c + vec2(3.0, -3.0), c + vec2(6.0, 0.0));
            line(c + vec2(3.0, 3.0), c + vec2(6.0, 0.0));
        }
        Icon::SignIn => {
            line(c + vec2(6.0, -6.0), c + vec2(6.0, 6.0));
            line(c + vec2(6.0, -6.0), c + vec2(1.0, -6.0));
            line(c + vec2(6.0, 6.0), c + vec2(1.0, 6.0));
            line(c + vec2(-6.0, 0.0), c + vec2(2.0, 0.0));
            line(c + vec2(-1.0, -3.0), c + vec2(2.0, 0.0));
            line(c + vec2(-1.0, 3.0), c + vec2(2.0, 0.0));
        }
    }
}
