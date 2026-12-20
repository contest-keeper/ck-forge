//! The Modern shell: the sidebar with its three groups and the account card, the title bar with the
//! tools of the page, the foot with Back and Continue, and the settings page.

// The sidebar, the settings and the tools are long lists of rows.
#![allow(clippy::too_many_lines)]

use eframe::egui::{
    self, Align, Align2, Frame, Layout, Margin, Panel, Rect, Role, Sense, Stroke, Ui, WidgetInfo,
    pos2, vec2,
};

use super::{
    ADD, CHECK, EDIT, FILES, Forge, IMAGES, MAKE, PROFILE, PROFILES, RETIRE, SETTINGS, STEPS,
    STICKS, WRITE,
};
use crate::chrome;
use crate::contest::{Ask, Tab};
use crate::kit::{self, Icon};
use crate::theme::{Mode, Theme, Tokens, Weight, font};
use crate::widgets::{self, Btn};

pub(super) const SIDEBAR_MODERN: f32 = 210.0;

/// The height of the open account menu: two rows, the gaps and the line under them.
/// The open account menu: `rows` rows of 28, the gaps between them and the line above the card.
fn menu_height(rows: u8) -> f32 {
    f32::from(rows) * 30.0 + 1.0
}

/// What a sidebar row shows at its left.
enum Lead {
    Number(usize, bool),
    /// A download runs: how far it is, 0 to 1.
    Downloading(f32),
    Icon(Icon),
}

fn nav_row(
    ui: &mut Ui,
    t: &Tokens,
    lead: &Lead,
    text: &str,
    count: Option<usize>,
    on: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 28.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, text));
    if on {
        ui.painter().rect_filled(rect, t.s.radius, t.c.accent_soft);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, t.s.radius, t.c.soft);
    }
    let centre = pos2(rect.left() + 17.0, rect.center().y);
    let ink = if on { t.c.selected_text } else { t.c.text };
    match lead {
        Lead::Number(number, done) => {
            let fill = if on { t.c.accent } else { t.c.pushed };
            ui.painter().circle_filled(centre, 9.0, fill);
            let mark = if on { t.c.accent_text } else { t.c.muted };
            if *done && !on {
                ui.painter().circle_filled(centre, 9.0, t.c.ok_bg);
                kit::paint_icon(ui.painter(), Icon::Check, centre, t.c.ok);
            } else if *done {
                kit::paint_icon(ui.painter(), Icon::Check, centre, mark);
            } else {
                ui.painter().text(
                    centre,
                    Align2::CENTER_CENTER,
                    number + 1,
                    font(Weight::Semibold, 11.0),
                    mark,
                );
            }
        }
        Lead::Downloading(fraction) => {
            ui.painter().circle_filled(centre, 9.0, t.c.pushed);
            let sweep = std::f32::consts::TAU * fraction.clamp(0.0, 1.0);
            let ring = (0..=32_u8)
                .map(|at| {
                    let angle = -std::f32::consts::FRAC_PI_2 + sweep * f32::from(at) / 32.0;
                    centre + vec2(angle.cos(), angle.sin()) * 8.5
                })
                .collect();
            ui.painter()
                .add(egui::Shape::line(ring, Stroke::new(2.0, t.c.accent)));
            kit::paint_icon(ui.painter(), Icon::Download, centre, t.c.accent);
        }
        Lead::Icon(icon) => kit::paint_icon(
            ui.painter(),
            *icon,
            centre,
            if on { t.c.accent } else { t.c.muted },
        ),
    }
    ui.painter().text(
        pos2(rect.left() + 34.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font(Weight::Semibold, t.s.rem),
        ink,
    );
    if let Some(count) = count {
        ui.painter().text(
            pos2(rect.right() - 10.0, rect.center().y),
            Align2::RIGHT_CENTER,
            count,
            font(Weight::Regular, t.s.hint),
            t.c.muted,
        );
    }
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            t.s.radius,
            Stroke::new(2.0, t.c.accent),
            egui::StrokeKind::Inside,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn group_label(ui: &mut Ui, t: &Tokens, text: &str, first: bool) {
    ui.add_space(if first { 2.0 } else { 12.0 });
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 18.0), Sense::hover());
    ui.painter().text(
        pos2(rect.left() + 8.0, rect.center().y),
        Align2::LEFT_CENTER,
        text,
        font(Weight::Semibold, t.s.hint),
        t.c.muted,
    );
}

impl Forge {
    /// The plus of the profile pages: a new profile, in the editor.
    pub(super) fn new_profile(&mut self, ctx: &egui::Context) {
        if self.contest.start_new(&mut self.state) {
            self.open_editor(ctx);
        }
    }

    /// The last sub-step's Save: back to the page the editor came from, once the profile is saved.
    pub(super) fn save_and_leave_editor(&mut self, ctx: &egui::Context) {
        match self.state.save_profile() {
            Ok(path) => {
                self.contest.sync_hub(ctx, &mut self.state, path);
                self.go(self.edit_from, ctx);
            }
            Err(why) => self.leave_failure = why,
        }
    }

    pub(super) fn open_editor(&mut self, ctx: &egui::Context) {
        if self.step != EDIT {
            self.edit_from = self.step;
        }
        self.tab = Tab::General;
        self.go(EDIT, ctx);
    }

    /// What a profile page asked for.
    pub(super) fn after_pick(&mut self, ask: Option<Ask>, ctx: &egui::Context) {
        match ask {
            Some(Ask::Edit) => self.open_editor(ctx),
            // The profile is gone: leaving must not save what is left of it.
            Some(Ask::Leave) => self.step = self.edit_from,
            None => {}
        }
    }

    pub(super) fn sidebar_modern(&mut self, ui: &mut Ui, t: &Tokens) {
        let shown = Panel::left("side")
            .exact_size(SIDEBAR_MODERN)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(t.c.side_bg)
                    .inner_margin(Margin::symmetric(6, 10)),
            )
            .show(ui, |ui| {
                Panel::bottom("side-foot")
                    .resizable(false)
                    .show_separator_line(false)
                    .frame(Frame::new().inner_margin(Margin::symmetric(0, 2)))
                    .show(ui, |ui| self.account_card(ui, t));
                if chrome::controls() == chrome::Controls::Floating {
                    // Room for the traffic lights, which also move the window.
                    let (_, response) = ui.allocate_exact_size(
                        vec2(ui.available_width(), chrome::MAC_SPACER),
                        Sense::click_and_drag(),
                    );
                    chrome::drag_area(ui, &response);
                }
                egui::ScrollArea::vertical()
                    .id_salt("side-nav")
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 1.0;
                        group_label(ui, t, "Make a stick", true);
                        for (at, step) in STEPS.iter().enumerate().take(WRITE + 1) {
                            let download = self.make.download_progress().filter(|_| at == MAKE);
                            let lead = match download {
                                Some(fraction) => Lead::Downloading(fraction),
                                None => Lead::Number(at, self.step_done(at)),
                            };
                            // The profile editor is the first step's page.
                            let on = self.step == at
                                || (at == PROFILE
                                    && self.step == EDIT
                                    && self.edit_from == PROFILE);
                            let mut row = nav_row(ui, t, &lead, step.title, None, on);
                            if let Some(fraction) = download {
                                row = row.on_hover_text(format!(
                                    "Downloading Keeper OS: {:.0}%",
                                    fraction * 100.0
                                ));
                            }
                            if row.clicked() {
                                self.go(at, ui.ctx());
                            }
                        }
                        group_label(ui, t, "Library", false);
                        let counts = [self.contest.count(), None, self.files.count()];
                        let library = [
                            (PROFILES, Icon::Document),
                            (IMAGES, Icon::Disc),
                            (FILES, Icon::Document),
                        ];
                        for ((at, icon), count) in library.into_iter().zip(counts) {
                            let on = self.step == at
                                || (at == PROFILES
                                    && self.step == EDIT
                                    && self.edit_from == PROFILES);
                            if nav_row(ui, t, &Lead::Icon(icon), STEPS[at].title, count, on)
                                .clicked()
                            {
                                self.go(at, ui.ctx());
                            }
                        }
                        group_label(ui, t, "Other", false);
                        for (at, icon, text) in [
                            (ADD, Icon::Plus, "Add sticks to Hub\u{2026}"),
                            (RETIRE, Icon::Trash, "Retire old sticks\u{2026}"),
                            (CHECK, Icon::Check, "Check stick\u{2026}"),
                        ] {
                            if nav_row(ui, t, &Lead::Icon(icon), text, None, self.step == at)
                                .clicked()
                            {
                                self.go(at, ui.ctx());
                            }
                        }
                    });
            });
        let rect = shown.response.rect;
        ui.painter().rect_filled(
            Rect::from_min_size(
                pos2(rect.right() - 1.0, rect.top()),
                vec2(1.0, rect.height()),
            ),
            0.0,
            t.c.line,
        );
    }

    /// The Upgrade button, and the account card that expands into Settings and Sign out.
    fn account_card(&mut self, ui: &mut Ui, t: &Tokens) {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        self.hub.activity(ui);
        if let Some(version) = self.update.waiting_version().map(str::to_owned) {
            Frame::new()
                .fill(t.c.accent_soft)
                .corner_radius(t.s.radius_lg)
                .inner_margin(Margin::symmetric(10, 8))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let (rect, _) = ui.allocate_exact_size(vec2(26.0, 26.0), Sense::hover());
                        ui.painter().circle_filled(rect.center(), 13.0, t.c.accent);
                        kit::paint_icon(
                            ui.painter(),
                            Icon::Download,
                            rect.center(),
                            t.c.accent_text,
                        );
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            widgets::strong(ui, "Update available");
                            widgets::hint(ui, &format!("Version {version}"));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if Btn::new("Update").primary().small().show(ui).clicked() {
                                self.update.reopen();
                            }
                        });
                    });
                });
            ui.add_space(4.0);
        }
        let account = self.hub.account();
        let open_id = egui::Id::unique("account-open");
        let mut open = ui.data(|d| d.get_temp::<bool>(open_id)).unwrap_or(false);
        // The menu slides open and shut instead of jumping.
        let slide = ui.ctx().animate_bool_with_time(open_id, open, 0.15);
        let frame = Frame::new()
            .fill(t.c.panel)
            .stroke(Stroke::new(1.0, if open { t.c.text } else { t.c.line }))
            .corner_radius(t.s.radius_lg)
            .inner_margin(Margin::symmetric(4, 4));
        frame.show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            if slide > 0.0 {
                let room = ui
                    .allocate_exact_size(
                        vec2(
                            ui.available_width(),
                            menu_height(2 + u8::from(account.can_switch)) * slide,
                        ),
                        Sense::hover(),
                    )
                    .0;
                let mut menu = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(room)
                        .layout(Layout::top_down(Align::Min)),
                );
                menu.set_clip_rect(room.intersect(ui.clip_rect()));
                menu.spacing_mut().item_spacing.y = 2.0;
                let ui = &mut menu;
                if nav_row(
                    ui,
                    t,
                    &Lead::Icon(Icon::Gear),
                    "Settings",
                    None,
                    self.step == SETTINGS,
                )
                .clicked()
                {
                    self.go(SETTINGS, ui.ctx());
                }
                if account.can_switch
                    && nav_row(
                        ui,
                        t,
                        &Lead::Icon(Icon::Gear),
                        "Switch organization",
                        None,
                        false,
                    )
                    .clicked()
                {
                    self.hub.switch_organization();
                }
                if account.signed_in {
                    if nav_row(ui, t, &Lead::Icon(Icon::SignOut), "Sign out", None, false).clicked()
                    {
                        ui.data_mut(|d| d.insert_temp(egui::Id::unique("sign-out-ask"), true));
                    }
                } else if nav_row(ui, t, &Lead::Icon(Icon::SignOut), "Sign in", None, false)
                    .clicked()
                {
                    self.hub.begin_sign_in(ui.ctx(), &self.state);
                }
                let line = ui
                    .allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover())
                    .0;
                ui.painter().rect_filled(line, 0.0, t.c.line);
            }
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), 38.0), Sense::click());
            response.widget_info(|| {
                WidgetInfo::labeled(Role::Button, true, format!("Account: {}", account.title))
            });
            kit::avatar(
                ui.painter(),
                t,
                pos2(rect.left() + 18.0, rect.center().y),
                12.0,
                &account.initials,
                account.signed_in,
            );
            // A long address ends in an ellipsis inside the card; the whole one is on hover.
            let mut job = egui::text::LayoutJob::simple_singleline(
                account.subtitle.clone(),
                font(Weight::Semibold, t.s.rem),
                t.c.text,
            );
            job.wrap = egui::text::TextWrapping {
                max_width: rect.width() - 38.0 - 26.0,
                max_rows: 1,
                break_anywhere: true,
                overflow_character: Some('\u{2026}'),
            };
            let galley = ui.painter().layout_job(job);
            ui.painter().galley(
                pos2(
                    rect.left() + 38.0,
                    rect.center().y - 8.0 - galley.size().y / 2.0,
                ),
                galley,
                t.c.text,
            );
            response.clone().on_hover_text(match &account.organization {
                Some(organization) => format!("{}\n{organization}", account.subtitle),
                None => account.subtitle.clone(),
            });
            let dot = if account.signed_in {
                t.c.ok
            } else {
                t.c.disabled
            };
            ui.painter()
                .circle_filled(pos2(rect.left() + 42.0, rect.center().y + 9.0), 3.0, dot);
            // The organization the admin works in; "Keeper Hub" until the Hub has said.
            let line = if account.signed_in {
                (account.organization.clone()).unwrap_or_else(|| "Keeper Hub".to_owned())
            } else {
                "Not signed in".to_owned()
            };
            let mut job = egui::text::LayoutJob::simple_singleline(
                line,
                font(Weight::Regular, t.s.hint),
                t.c.muted,
            );
            job.wrap = egui::text::TextWrapping {
                max_width: rect.width() - 50.0 - 26.0,
                max_rows: 1,
                break_anywhere: true,
                overflow_character: Some('\u{2026}'),
            };
            let galley = ui.painter().layout_job(job);
            ui.painter().galley(
                pos2(
                    rect.left() + 50.0,
                    rect.center().y + 9.0 - galley.size().y / 2.0,
                ),
                galley,
                t.c.muted,
            );
            kit::paint_icon(
                ui.painter(),
                if open {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronUp
                },
                pos2(rect.right() - 12.0, rect.center().y),
                t.c.muted,
            );
            if response.clicked() {
                open = !open;
            }
        });
        ui.data_mut(|d| d.insert_temp(open_id, open));
        self.sign_out_question(ui.ctx());
        self.hub.dialog(ui.ctx());
        self.files.dialog(ui.ctx());
    }

    /// One stray press must not end the session: ask first.
    fn sign_out_question(&mut self, ctx: &egui::Context) {
        let id = egui::Id::unique("sign-out-ask");
        if !ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false) {
            return;
        }
        let choice = widgets::confirm(
            ctx,
            "sign-out",
            400.0,
            "Sign out of the Hub?",
            "You can sign in again any time.",
            "Sign out",
        );
        match choice {
            Some(true) => {
                self.hub.end_session();
                ctx.data_mut(|d| d.insert_temp(id, false));
            }
            Some(false) => {
                ctx.data_mut(|d| d.insert_temp(id, false));
            }
            None => {}
        }
    }

    /// The title bar of a page, with the tools of that page at the right.
    pub(super) fn head_modern(&mut self, ui: &mut Ui, t: &Tokens) {
        Panel::top("head")
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(t.c.bg)
                    .inner_margin(Margin::symmetric(16, 8)),
            )
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_min_height(28.0);
                // The tools first, from the right; the title takes what is left and is cut short
                // in a narrow window instead of running under them.
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    self.tools(ui);
                    ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                        self.title_modern(ui, t);
                    });
                });
            });
        let rect = ui.min_rect();
        let _ = rect;
    }

    fn title_modern(&mut self, ui: &mut Ui, t: &Tokens) {
        let title = |ui: &mut Ui, text: &str| {
            ui.label(
                egui::RichText::new(text)
                    .font(font(Weight::Semibold, t.s.h1))
                    .color(t.c.text),
            );
        };
        if matches!(self.step, MAKE | IMAGES) && self.make.is_building() {
            if kit::icon_button(ui, Icon::Back, "Back to the images").clicked() {
                self.make.open_build();
            }
            title(ui, &format!("{} \u{b7} Build here", STEPS[self.step].title));
            return;
        }
        if self.step == SETTINGS && self.settings_advanced {
            if kit::icon_button(ui, Icon::Back, "Back to the settings").clicked() {
                self.settings_advanced = false;
            }
            title(ui, "Settings \u{b7} Advanced");
            return;
        }
        if self.step != EDIT {
            title(ui, STEPS[self.step].title);
            return;
        }
        if kit::icon_button(ui, Icon::Back, "Back").clicked() {
            self.go(self.edit_from, ui.ctx());
        }
        let from = STEPS[self.edit_from].title;
        ui.label(
            egui::RichText::new(from)
                .font(font(Weight::Regular, t.s.rem))
                .color(t.c.muted),
        );
        ui.label(egui::RichText::new("\u{203a}").color(t.c.muted));
        let name = self
            .state
            .profile
            .as_ref()
            .map(|p| p.name.clone())
            .filter(|name| !name.trim().is_empty())
            .unwrap_or_else(|| "New profile".to_owned());
        let unsaved = self.state.is_unsaved() || self.state.profile_path.is_none();
        // shortcut: room for the "Unsaved" pill is a fixed width; measure it if the pill text changes.
        let pill_room = if unsaved { 72.0 } else { 0.0 };
        ui.scope(|ui| {
            ui.set_max_width((ui.available_width() - pill_room).max(0.0));
            title(ui, &name);
        });
        if unsaved {
            widgets::pill(ui, widgets::Tone::Info, "Unsaved");
        }
    }

    /// The icon buttons and buttons at the right of the title, from the right edge in.
    fn tools(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        match self.step {
            PROFILE | PROFILES => {
                if self.step == PROFILES && Btn::new("Make a stick").primary().show(ui).clicked() {
                    self.go(MAKE, &ctx);
                }
                let signed = self.state.hub_email.is_some();
                if kit::icon_group(ui, &[(Icon::Plus, "New profile", true)]) == Some(0) {
                    self.new_profile(&ctx);
                }
                if refresh_button(ui, "Refresh", "Refresh from the Hub", signed) {
                    self.contest.refresh_hub(&ctx);
                }
            }
            EDIT => self.contest.editor_tools(ui, &mut self.state),
            MAKE | IMAGES if self.make.is_building() => {}
            MAKE | IMAGES => {
                let signed = self.state.hub_email.is_some();
                let items = [
                    (Icon::Plus, "Build one here", true),
                    (Icon::Folder, "Use an image file from this computer", true),
                ];
                match kit::icon_group(ui, &items) {
                    Some(0) => self.make.open_build(),
                    Some(1) => self.make.pick_image_file(&ctx),
                    _ => {}
                }
                if refresh_button(ui, "Check the Hub", "Check the Hub for images", signed) {
                    self.make.refresh_images(&ctx);
                }
            }
            FILES => {
                let signed = self.state.hub_email.is_some();
                if Btn::new("Add from this computer\u{2026}")
                    .primary()
                    .enabled(signed)
                    .show(ui)
                    .clicked()
                {
                    self.files.add_from_computer();
                }
                if refresh_button(ui, "Refresh", "Refresh from the Hub", signed) {
                    self.files.refresh(&ctx);
                }
            }
            _ => {}
        }
    }

    /// Back and Continue under the make steps. The last step has its own button.
    pub(super) fn foot_modern(&mut self, ui: &mut Ui, t: &Tokens) {
        let shown = Panel::bottom("foot")
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(t.c.bg)
                    .inner_margin(Margin::symmetric(16, 8)),
            )
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    if self.has_footer_message(t) {
                        self.footer_message(ui, t);
                    }
                    ui.horizontal(|ui| {
                        let editing = self.step == EDIT;
                        if self.step > PROFILE && Btn::new("Back").show(ui).clicked() {
                            // Editing steps through the sub-steps; the first one leaves the editor.
                            if editing && let Some(prev) = self.tab.prev() {
                                self.tab = prev;
                            } else {
                                let back = if editing {
                                    self.edit_from
                                } else {
                                    self.step - 1
                                };
                                self.go(back, ui.ctx());
                            }
                        }
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            match self.step {
                                STICKS => {
                                    let enabled = self.make.can_ask_erase(&self.state);
                                    if Btn::new("Erase and write\u{2026}")
                                        .primary()
                                        .enabled(enabled)
                                        .show(ui)
                                        .clicked()
                                    {
                                        self.make.ask_erase();
                                    }
                                }
                                WRITE => {}
                                EDIT => {
                                    let ready = self.state.profile.is_some();
                                    let last = self.tab.next().is_none();
                                    let label = if last { "Save" } else { "Next" };
                                    if Btn::new(label).primary().enabled(ready).show(ui).clicked() {
                                        if let Some(next) = self.tab.next() {
                                            self.tab = next;
                                        } else {
                                            self.save_and_leave_editor(ui.ctx());
                                        }
                                    }
                                }
                                _ => {
                                    let ready = self.state.profile.is_some();
                                    if Btn::new("Continue")
                                        .primary()
                                        .enabled(ready)
                                        .show(ui)
                                        .clicked()
                                    {
                                        self.go(self.step + 1, ui.ctx());
                                    }
                                }
                            }
                        });
                    });
                });
            });
        let rect = shown.response.rect;
        ui.painter().rect_filled(
            Rect::from_min_size(rect.left_top(), vec2(rect.width(), 1.0)),
            0.0,
            t.c.line,
        );
    }

    /// The settings page: the account, the look, updates and the rest.
    pub(super) fn settings_page(&mut self, ui: &mut Ui, t: &Tokens) {
        if self.settings_advanced {
            self.settings_advanced_page(ui);
            return;
        }
        kit::section_label(ui, "Hub account");
        let account = self.hub.account();
        kit::group(ui, |ui| {
            if let (true, Some((_, name))) = (account.signed_in, self.state.hub_org.clone()) {
                settings_row(ui, t, "Organization", &name, |ui| {
                    if account.can_switch && Btn::new("Switch").small().show(ui).clicked() {
                        self.hub.switch_organization();
                    }
                });
                kit::separator(ui);
            }
            let title = if account.signed_in {
                format!("Signed in as {}", account.subtitle)
            } else {
                "Not signed in".to_owned()
            };
            settings_row(ui, t, &title, "", |ui| {
                if !account.signed_in {
                    if Btn::new("Sign in").small().show(ui).clicked() {
                        self.hub.begin_sign_in(ui.ctx(), &self.state);
                    }
                } else if Btn::new("Sign out").small().danger().show(ui).clicked() {
                    ui.data_mut(|d| d.insert_temp(egui::Id::unique("sign-out-ask"), true));
                }
            });
        });
        kit::section_label(ui, "Appearance");
        let look = self.state.look();
        kit::group(ui, |ui| {
            kit::form_row(ui, "Look", "", |ui, _| {
                let mut theme = look.theme;
                if kit::segmented(
                    ui,
                    &mut theme,
                    &[(Theme::Modern, "Default"), (Theme::Classic, "Classic")],
                ) {
                    self.state.set_theme(theme);
                }
            });
            kit::separator(ui);
            kit::form_row(ui, "Mode", "", |ui, _| {
                let current = if self.state.follows_system() {
                    None
                } else {
                    Some(look.mode)
                };
                let mut choice = current;
                let changed = kit::segmented(
                    ui,
                    &mut choice,
                    &[
                        (None, "System"),
                        (Some(Mode::Light), "Light"),
                        (Some(Mode::Dark), "Dark"),
                    ],
                );
                if changed {
                    match choice {
                        None => {
                            self.state.clear_mode();
                            if let Some(system) = ui.ctx().system_theme() {
                                self.state.follow_system(system == egui::Theme::Dark);
                            }
                        }
                        Some(mode) => self.state.set_mode(mode),
                    }
                }
            });
        });
        kit::section_label(ui, "About");
        let waiting = self.update.waiting_version().is_some();
        kit::group(ui, |ui| {
            let status = if self.update.checking() {
                "Checking\u{2026}"
            } else if waiting {
                "Update available"
            } else {
                "Up to date"
            };
            let version = format!("Version {} \u{b7} {status}", crate::update::VERSION);
            settings_row_with(ui, t, true, "Keeper Forge", &version, |ui| {
                let button = Btn::new("Check for updates")
                    .small()
                    .enabled(!self.update.checking());
                if button.show(ui).clicked() {
                    self.update.check_now(ui.ctx());
                }
            });
        });
        kit::section_label(ui, "More");
        kit::group(ui, |ui| {
            let (rect, response) =
                ui.allocate_exact_size(vec2(ui.available_width(), 44.0), Sense::click());
            response.widget_info(|| WidgetInfo::labeled(Role::Button, true, "Advanced"));
            if response.hovered() {
                ui.painter().rect_filled(rect, t.s.radius, t.c.soft);
            }
            ui.painter().text(
                pos2(rect.left() + 12.0, rect.center().y),
                Align2::LEFT_CENTER,
                "Advanced",
                font(Weight::Semibold, t.s.rem),
                t.c.text,
            );
            kit::paint_icon(
                ui.painter(),
                Icon::ChevronRight,
                pos2(rect.right() - 16.0, rect.center().y),
                t.c.muted,
            );
            if response
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .clicked()
            {
                self.settings_advanced = true;
            }
        });
    }
}

/// A row of a settings group: the title with a muted line under it, the control at the right.
fn settings_row(ui: &mut Ui, t: &Tokens, title: &str, sub: &str, control: impl FnOnce(&mut Ui)) {
    settings_row_with(ui, t, false, title, sub, control);
}

fn settings_row_with(
    ui: &mut Ui,
    t: &Tokens,
    icon: bool,
    title: &str,
    sub: &str,
    control: impl FnOnce(&mut Ui),
) {
    Frame::new()
        .inner_margin(Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_min_height(if icon { 52.0 } else { t.s.control });
            widgets::row(
                ui,
                |ui| {
                    // A title alone is centred on the control at the right, as in a form row.
                    if !icon && sub.is_empty() {
                        ui.add_space(((t.s.control - t.s.rem * 1.35) / 2.0).max(0.0));
                    }
                    ui.horizontal(|ui| {
                        if icon {
                            widgets::forge_icon(ui, 36.0);
                        }
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            widgets::strong(ui, title);
                            if !sub.is_empty() {
                                ui.label(
                                    egui::RichText::new(sub)
                                        .font(font(Weight::Regular, t.s.hint))
                                        .color(t.c.muted),
                                );
                            }
                        });
                    });
                },
                control,
            );
        });
}

impl Forge {
    /// The page "Settings · Advanced": developer tools, where Forge keeps its files, and the reset.
    fn settings_advanced_page(&mut self, ui: &mut Ui) {
        kit::section_label(ui, "Developer tools");
        kit::group(ui, |ui| {
            let mut dev = self.state.dev_tools();
            kit::form_row(
                ui,
                "Developer tools",
                "Write into a file, and show virtual disks (Sticks step).",
                |ui, _| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if kit::switch(ui, &mut dev, "Developer tools").changed() {
                            self.state.set_dev_tools(dev);
                        }
                    });
                },
            );
        });
        kit::section_label(ui, "Files on this computer");
        kit::group(ui, |ui| {
            let folder = self.state.data().map(std::path::Path::to_path_buf);
            let shown = folder.as_deref().map_or_else(
                || "Not available".to_owned(),
                |path| path.display().to_string(),
            );
            kit::form_row(
                ui,
                "Forge folder",
                "Profiles, wallpapers and window.json.",
                |ui, _| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if let Some(folder) = &folder
                            && kit::icon_button(ui, Icon::Folder, "Show in folder").clicked()
                        {
                            let _ = open::that(folder);
                        }
                        widgets::mono(ui, &shown);
                    });
                },
            );
            kit::separator(ui);
            let log = crate::log::path();
            let name = log
                .file_name()
                .map_or_else(String::new, |name| name.to_string_lossy().into_owned());
            kit::form_row(
                ui,
                "Log file",
                "One line per step; never holds passwords. Send it when asked.",
                |ui, _| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if Btn::new("Show in folder").small().show(ui).clicked() {
                            let _ = open::that(log.parent().unwrap_or(&log));
                        }
                        widgets::mono(ui, &name);
                    });
                },
            );
            kit::separator(ui);
            let image = self.state.base_path().map(crate::make::format::file_name);
            kit::form_row(
                ui,
                "Remembered base image",
                "Used for the next stick until you choose another.",
                |ui, _| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if image.is_some() && Btn::new("Forget").small().show(ui).clicked() {
                            self.state.set_base_path(None);
                        }
                        widgets::mono(ui, image.as_deref().unwrap_or("None"));
                    });
                },
            );
        });
        kit::section_label(ui, "Reset");
        kit::group(ui, |ui| {
            let asking = ui.make_persistent_id("reset-window-ask");
            let mut ask = ui.data(|d| d.get_temp::<bool>(asking)).unwrap_or(false);
            kit::form_row(
                ui,
                "Appearance and choices",
                "Theme, mode, developer tools and the remembered image. Profiles are not touched.",
                |ui, _| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        // Asked first: the choices are lost for good.
                        if ask {
                            if Btn::new("Cancel").small().show(ui).clicked() {
                                ask = false;
                            }
                            if Btn::new("Reset").small().danger().show(ui).clicked() {
                                self.state.reset_window();
                                ask = false;
                            }
                        } else if Btn::new("Reset window settings\u{2026}")
                            .small()
                            .show(ui)
                            .clicked()
                        {
                            ask = true;
                        }
                    });
                },
            );
            ui.data_mut(|d| d.insert_temp(asking, ask));
        });
    }
}

/// A small text button for the title bar that asks the Hub again. Off when signed out.
fn refresh_button(ui: &mut Ui, text: &str, tip: &str, signed: bool) -> bool {
    Btn::new(text)
        .enabled(signed)
        .show(ui)
        .on_hover_text(tip)
        .clicked()
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;

    #[test]
    fn about_shows_the_built_version_and_the_check_button() {
        let mut forge = Forge::sample();
        forge.step = SETTINGS;
        let mut harness = Harness::builder()
            .with_size([1100.0, 756.0])
            .with_accessibility_check(false)
            .build_ui(move |ui| forge.draw(ui));
        harness.run_steps(4);
        let version = format!("Version {} \u{b7} Up to date", crate::update::VERSION);
        harness.get_by_label(&version);
        harness.get_by_label("Check for updates");
        harness.get_by_label("Advanced");
    }

    #[test]
    fn classic_footer_matches_continue_button_and_fits_minimum_window() {
        let mut forge = Forge::sample();
        forge.state.set_theme(Theme::Classic);
        forge.hub = crate::side::hub_sign_in::Screen::pairing("ABCD-EFGH");
        let mut harness = Harness::builder()
            .with_size([760.0, 560.0])
            .with_accessibility_check(false)
            .build_ui(move |ui| forge.draw(ui));
        harness.run_steps(4);
        harness.get_by_label("Continue");
        harness.get_by_label("Not saved yet. Selecting Continue will save it.");
    }
}
