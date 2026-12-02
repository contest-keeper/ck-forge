//! The window: a sidebar of steps and the page beside it, with its title above and the way on
//! below. The rules are those of `App.svelte` of the earlier web window.

use eframe::egui::{
    self, Align, Color32, Frame, Layout, Margin, Panel, Rect, Role, ScrollArea, Sense, Stroke,
    StrokeKind, TextFormat, Ui, WidgetInfo, pos2, text::LayoutJob, vec2,
};

use crate::side::{hub_sign_in, settings, update_prompt};
use crate::state::AppState;
use crate::theme::{self, Tokens, Weight, font, tokens};
use crate::widgets::{self, Bevel, Btn, Tone};
use crate::{contest, make};

const SIDEBAR: f32 = 248.0;
/// The width of the sidebar in the Modern look, from the design handoff.
const SIDEBAR_MODERN: f32 = 232.0;

struct Step {
    title: &'static str,
    hint: &'static str,
    blurb: &'static str,
}

const STEPS: [Step; 9] = [
    Step {
        title: "Contest",
        hint: "Name, desktop, bookmarks",
        blurb: "Name the profile and choose the contest it is for.",
    },
    Step {
        title: "Branding",
        hint: "Desktop picture, welcome text, bookmarks",
        blurb: "What contestants see on the desktop.",
    },
    Step {
        title: "Network",
        hint: "Sites, Wi-Fi, Bluetooth, USB",
        blurb: "Where sticks report, what they can reach and how they connect.",
    },
    Step {
        title: "Screen recording",
        hint: "Mode, upload, retention",
        blurb: "When sticks record the screen and how long recordings are kept.",
    },
    Step {
        title: "Base image",
        hint: "The Keeper OS image to write",
        blurb: "The Linux system to put on each stick.",
    },
    Step {
        title: "Sticks to write",
        hint: "Find the USB sticks",
        blurb: "Choose the USB sticks plugged into this computer.",
    },
    Step {
        title: "Review and write",
        hint: "Erase and write USB",
        blurb: "Check the choices, confirm, then erase and write.",
    },
    Step {
        title: "Retire old sticks",
        hint: "Old keys of rewritten sticks",
        blurb: "Keys issued to sticks you have written.",
    },
    Step {
        title: "Add sticks to Hub",
        hint: "Sticks written while offline",
        blurb: "Check which written sticks the Hub has, and add the others.",
    },
];

/// The steps of the profile; leaving one of them saves.
pub const CONTEST: usize = 0;
pub const BRANDING: usize = 1;
pub const CONNECTIVITY: usize = 2;
pub const RECORDING: usize = 3;
/// The first of the three pages that make sticks: the base image, the sticks, the write.
pub const MAKE: usize = 4;
pub const STICKS: usize = 5;
pub const WRITE: usize = 6;
pub const RETIRE: usize = 7;
/// Like `RETIRE`, a page beside the steps, reached from its own button.
pub const ADD: usize = 8;

pub struct Forge {
    pub state: AppState,
    pub step: usize,
    /// Why Continue stayed on the profile.
    pub leave_failure: String,
    /// The steps that were opened in this run. The settings steps are only ticked once they were.
    visited: [bool; STEPS.len()],
    pub contest: contest::Page,
    pub make: make::Page,
    pub hub: hub_sign_in::Screen,
    pub settings: settings::Panel,
    pub update: update_prompt::Banner,
    /// A close was refused because something was running.
    close_refused: bool,
    /// Where Back returns from the pages beside the steps.
    before_retire: Option<usize>,
}

impl Forge {
    /// The window as it starts for a person: their Forge folder, their Hub session, the update check.
    pub fn new() -> Self {
        Self::with(
            AppState::load(crate::folder::data_dir()),
            hub_sign_in::Screen::from_vault(),
            update_prompt::Banner::default(),
        )
    }

    /// A window that touches nothing of this computer: no folder, no vault, no network.
    #[cfg(test)]
    pub fn sample() -> Self {
        Self::with(
            AppState::load(None),
            hub_sign_in::Screen::new(hub_sign_in::State::SignedOut),
            update_prompt::Banner::quiet(),
        )
    }

    fn with(state: AppState, hub: hub_sign_in::Screen, update: update_prompt::Banner) -> Self {
        Self {
            state,
            step: CONTEST,
            leave_failure: String::new(),
            visited: [false; STEPS.len()],
            contest: contest::Page::default(),
            make: make::Page::default(),
            hub,
            settings: settings::Panel::default(),
            update,
            close_refused: false,
            before_retire: None,
        }
    }

    /// Moves to the next step, by the same rule as the sidebar.
    fn next(&mut self, ctx: &egui::Context) {
        self.go(self.step + 1, ctx);
    }

    /// Moves to a step. The profile is saved once, in the Forge folder when it has no file yet, and
    /// synced to the Hub, when the move goes on from an editing page or reaches Make, which writes
    /// sticks from the file. A profile with problems stays where it is, and the problems are shown.
    /// Retiring needs the Hub only, so a broken profile does not stand in its way.
    fn go(&mut self, target: usize, ctx: &egui::Context) {
        self.leave_failure.clear();
        let saves = target < RETIRE
            && (target > self.step
                || (target >= MAKE && (self.step < MAKE || self.step >= RETIRE)));
        if saves {
            match self.state.save_profile() {
                Ok(path) => self.contest.sync_hub(ctx, &mut self.state, path),
                Err(why) => {
                    self.leave_failure = why;
                    // Between the editing pages the move goes on, so the page that holds the
                    // field to correct stays reachable; Make needs the saved file.
                    if target >= MAKE {
                        return;
                    }
                }
            }
        }
        if self.step == RETIRE && target != RETIRE {
            self.make.leave_retire();
        }
        if target == ADD && self.step != ADD {
            self.make.enter_add();
        }
        if target >= RETIRE {
            if self.step < RETIRE {
                self.before_retire = Some(self.step);
            }
        } else {
            self.before_retire = None;
        }
        // Only a move that goes ahead drops the old page's notices; a refused one keeps them.
        if target != self.step {
            self.contest.clear_messages();
        }
        self.step = target;
    }

    /// Refuses to close while something runs: a stick write runs on a thread of this program, and
    /// closing would cut it off before the sticks are read back and recorded.
    fn hold_close(&mut self, ctx: &egui::Context) {
        if !self.state.busy {
            self.close_refused = false;
        } else if ctx.input(|input| input.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.close_refused = true;
        }
    }

    pub fn draw(&mut self, ui: &mut Ui) {
        let ctx = ui.ctx().clone();
        if let Some(system) = ctx.system_theme() {
            self.state.follow_system(system == egui::Theme::Dark);
        }
        theme::apply(&ctx, self.state.look());
        // New fonts take effect with the next frame; text in them cannot be laid out before.
        let semibold = font(Weight::Semibold, 1.0).family;
        if !ctx.fonts(|fonts| fonts.definitions().families.contains_key(&semibold)) {
            ctx.request_repaint();
            return;
        }
        self.contest.poll(&ctx, &mut self.state);
        self.make.poll(&ctx, &mut self.state);
        self.hub.poll(&ctx, &mut self.state);
        self.hold_close(&ctx);
        // The dialog takes the input only from its second frame on. So the first frame draws
        // nothing else that a click or a key could still act on.
        if self.update.appearing() {
            self.update.show(&ctx, &mut self.state);
            ctx.request_repaint();
            return;
        }

        self.visited[self.step] = true;
        let t = tokens(&ctx);
        ui.painter().rect_filled(ui.max_rect(), 0.0, t.c.bg);
        let window = ui.available_rect_before_wrap();
        self.sidebar(ui, &t);
        self.footer(ui, &t);
        header(ui, &t, self.step);
        self.body(ui, &t);
        if t.classic() {
            // `.win`: light along the top and left, dark along the bottom and right.
            let painter = ui.painter();
            for (min, max, color) in [
                (
                    window.min,
                    pos2(window.max.x, window.min.y + 1.0),
                    t.c.edge_hi,
                ),
                (
                    window.min,
                    pos2(window.min.x + 1.0, window.max.y),
                    t.c.edge_hi,
                ),
                (
                    pos2(window.min.x, window.max.y - 1.0),
                    window.max,
                    t.c.edge_lo,
                ),
                (
                    pos2(window.max.x - 1.0, window.min.y),
                    window.max,
                    t.c.edge_lo,
                ),
            ] {
                painter.rect_filled(Rect::from_min_max(min, max), 0.0, color);
            }
        }
        // Last, so the dialog is over everything.
        self.update.show(&ctx, &mut self.state);
    }

    fn sidebar(&mut self, ui: &mut Ui, t: &Tokens) {
        let shown = Panel::left("side")
            .exact_size(if t.classic() { SIDEBAR } else { SIDEBAR_MODERN })
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(t.c.side_bg).inner_margin(if t.classic() {
                Margin::symmetric(14, 20)
            } else {
                Margin::symmetric(8, 12)
            }))
            .show(ui, |ui| {
                let foot = Panel::bottom("side-foot")
                    .resizable(false)
                    .show_separator_line(false)
                    .frame(side_foot_frame(t))
                    .show(ui, |ui| self.side_foot(ui, t));
                if !t.classic() {
                    Panel::bottom("side-retire")
                        .resizable(false)
                        .show_separator_line(false)
                        .frame(Frame::new().inner_margin(Margin::symmetric(0, 6)))
                        .show(ui, |ui| {
                            // An update that was put off stays one click away, not only in the menu.
                            if self.update.waiting_offer()
                                && crate::side::account::update_row(ui, t).clicked()
                            {
                                self.update.reopen();
                            }
                            if add_row(ui, self.step == ADD).clicked() {
                                self.go(ADD, ui.ctx());
                            }
                            let signed_in = self.state.hub_email.is_some();
                            let row = retire_row(ui, self.step == RETIRE, signed_in);
                            if row.clicked() {
                                self.go(RETIRE, ui.ctx());
                            }
                        });
                }
                ui.spacing_mut().item_spacing.y = if t.classic() { 22.0 } else { 8.0 };
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = if t.classic() { 4.0 } else { 2.0 };
                    if !t.classic() {
                        brand_row(ui, t);
                    }
                    let saved = self.state.profile_path.is_some();
                    // A settings step is done once it was looked at and the profile is saved.
                    let seen = |at: usize| saved && self.visited[at];
                    let done = [
                        saved,
                        seen(BRANDING),
                        seen(CONNECTIVITY),
                        seen(RECORDING),
                        false,
                        false,
                        self.state.written,
                        false,
                        false,
                    ];
                    // Retiring is not a step of making sticks: it has its own button in the footer.
                    for (at, step) in STEPS.iter().enumerate().take(RETIRE) {
                        if !t.classic() && (at == CONTEST || at == MAKE) {
                            group_title(ui, t, if at == CONTEST { "PROFILE" } else { "WRITE" });
                        }
                        if step_button(ui, at, step, at == self.step, done[at]).clicked() {
                            self.go(at, ui.ctx());
                        }
                    }
                });
                foot.response.rect
            });
        if t.classic() {
            widgets::bevel(ui, shown.inner, Bevel::Sunken);
        }
        let rect = shown.response.rect;
        let (color, x) = if t.classic() {
            (t.c.edge_hi, rect.right())
        } else {
            (t.c.line, rect.right() - 1.0)
        };
        ui.painter().rect_filled(
            Rect::from_min_size(pos2(x, rect.top()), vec2(1.0, rect.height())),
            0.0,
            color,
        );
    }

    /// Sign-in, the profile's name and the settings (`.side-foot`).
    fn side_foot(&mut self, ui: &mut Ui, t: &Tokens) {
        ui.set_width(ui.available_width());
        if !t.classic() {
            crate::side::account::show(
                ui,
                t,
                &mut self.hub,
                &mut self.settings,
                &mut self.update,
                &mut self.state,
            );
            return;
        }
        ui.spacing_mut().item_spacing.y = 10.0;
        self.hub.show(ui, &self.state);
        let name = self
            .state
            .profile
            .as_ref()
            .map(|profile| profile.name.as_str())
            .filter(|name| !name.is_empty())
            .unwrap_or("No profile yet");
        widgets::paragraph(ui, name, Weight::Bold, t.rem(0.82), t.c.text, 1.35);
        self.settings.show(ui, &mut self.state);
    }

    fn footer(&mut self, ui: &mut Ui, t: &Tokens) {
        let shown = Panel::bottom("foot")
            .resizable(false)
            .show_separator_line(false)
            .frame(Frame::new().fill(t.c.foot_bg).inner_margin(t.s.foot_pad))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                ui.horizontal(|ui| {
                    // Room for a message of several lines before the button is centred beside it.
                    let mut height = t.s.button;
                    for _ in self.leave_failure.lines().skip(1).take(4) {
                        height += t.s.rem * 1.35;
                    }
                    ui.set_min_height(height);
                    if self.step > CONTEST
                        && Btn::new(if t.classic() { "Back" } else { "Previous" })
                            .show(ui)
                            .clicked()
                    {
                        let back = if self.step >= RETIRE {
                            self.before_retire.unwrap_or(MAKE)
                        } else {
                            self.step - 1
                        };
                        self.go(back, ui.ctx());
                    }
                    // In the footer so it is reachable from every step: retiring needs the Hub
                    // only, and a profile with problems must not stand in its way.
                    if self.step != RETIRE && t.classic() {
                        let retire = Btn::new("Retire old sticks…")
                            .small()
                            .enabled(self.state.hub_email.is_some())
                            .show(ui)
                            .on_disabled_hover_text(
                                "Please sign in to the Hub to retire old sticks.",
                            );
                        if retire.clicked() {
                            self.go(RETIRE, ui.ctx());
                        }
                    }
                    if self.step != ADD && t.classic() {
                        let add = Btn::new("Add sticks to Hub…").small().show(ui);
                        if add.clicked() {
                            self.go(ADD, ui.ctx());
                        }
                    }
                    // The button takes its place first; the message gets what is left.
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let more = if t.classic() {
                            self.step < MAKE
                        } else {
                            self.step < WRITE
                        };
                        if more {
                            let ready = self.state.profile.is_some();
                            if Btn::new(if t.classic() {
                                "Save and continue"
                            } else {
                                "Next"
                            })
                            .primary()
                            .enabled(ready)
                            .show(ui)
                            .clicked()
                            {
                                self.next(ui.ctx());
                            }
                        }
                        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                            self.footer_message(ui, t);
                        });
                    });
                });
            });
        let top = shown.response.rect.top();
        let color = if t.classic() { t.c.edge_hi } else { t.c.line };
        ui.painter().rect_filled(
            Rect::from_min_size(
                pos2(shown.response.rect.left(), top),
                vec2(shown.response.rect.width(), 1.0),
            ),
            0.0,
            color,
        );
    }

    /// Why the window stayed on the profile, or else what the profile's file holds.
    fn footer_message(&self, ui: &mut Ui, t: &Tokens) {
        if self.close_refused {
            widgets::note(
                ui,
                Tone::Warn,
                "An operation is still in progress. Please wait for it to finish, or cancel it, before closing.",
            );
        } else if !self.leave_failure.is_empty() {
            // As wide as its text, as in the earlier window.
            let galley = ui.painter().layout(
                self.leave_failure.clone(),
                font(Weight::Regular, t.s.rem),
                t.c.danger_text,
                ui.available_width() - 28.0,
            );
            ui.set_max_width(galley.size().x.ceil() + 28.0);
            ScrollArea::vertical()
                .id_salt("leave")
                .max_height(120.0)
                .show(ui, |ui| {
                    widgets::note(ui, Tone::Error, &self.leave_failure);
                });
        } else if self.step < MAKE {
            let text = match &self.state.profile_path {
                None => "Not saved yet. Selecting Next will save it.".to_owned(),
                Some(_) if self.state.is_unsaved() => {
                    "You have unsaved changes. Selecting Next will save them.".to_owned()
                }
                Some(_) => "\u{2713}".to_owned(),
            };
            let label = widgets::paragraph(ui, &text, Weight::Regular, t.s.hint, t.c.muted, 1.35);
            // The tick has no words, so the word "Saved" and the file are on hover.
            if let Some(path) = &self.state.profile_path {
                let saved = if self.state.is_unsaved() {
                    ""
                } else {
                    "Saved \u{b7} "
                };
                label.on_hover_text(format!("{saved}{}", path.display()));
            }
        }
    }

    /// Every result and failure of the page, in this one place above it, so none is lost below the fold.
    fn notice_strip(&self, ui: &mut Ui, t: &Tokens) {
        // A sync that failed after Continue is told on the way, so the profile's come first.
        let mut notices = self.contest.notices();
        match self.step {
            MAKE | STICKS | WRITE => notices.extend(self.make.notices(false)),
            RETIRE => notices.extend(self.make.notices(true)),
            _ => {}
        }
        if notices.iter().all(|(_, text)| text.is_empty()) {
            return;
        }
        Frame::new()
            .inner_margin(Margin {
                bottom: 0,
                ..t.s.body_pad
            })
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = t.s.gap;
                // Bounded, so a long list of failed keys cannot push the page out of the window.
                ScrollArea::vertical()
                    .id_salt("notices")
                    .max_height(ui.ctx().content_rect().height() * 0.3)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = t.s.gap;
                        for (tone, text) in notices {
                            widgets::note(ui, tone, text);
                        }
                    });
            });
    }

    fn body(&mut self, ui: &mut Ui, t: &Tokens) {
        egui::CentralPanel::default()
            .frame(Frame::new().fill(t.c.bg))
            .show(ui, |ui| {
                self.notice_strip(ui, t);
                // One scroll position for each page.
                ScrollArea::vertical()
                    .id_salt(("page", self.step))
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        Frame::new().inner_margin(t.s.body_pad).show(ui, |ui| {
                            // Wide cards on a big display leave empty space and tiny text.
                            ui.set_width(ui.available_width().min(1100.0));
                            ui.spacing_mut().item_spacing.y = t.s.gap;
                            match self.step {
                                CONTEST => self.contest.show(ui, &mut self.state),
                                BRANDING => self.contest.show_branding(ui, &mut self.state),
                                CONNECTIVITY => {
                                    self.contest.show_connectivity(ui, &mut self.state);
                                }
                                RECORDING => self.contest.show_recording(ui, &mut self.state),
                                MAKE => self.make.show_image(ui, &mut self.state),
                                STICKS => self.make.show_sticks(ui, &mut self.state),
                                WRITE => self.make.show_write(ui, &mut self.state),
                                RETIRE => self.make.show_retire(ui, &self.state),
                                _ => self.make.show_add(ui, &self.state),
                            }
                        });
                    });
            });
    }
}

impl eframe::App for Forge {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        self.update.poll(ui.ctx(), self.state.data());
        self.draw(ui);
    }
}

fn side_foot_frame(t: &Tokens) -> Frame {
    if !t.classic() {
        // The design's footer: no box, only the account button with a line above it.
        return Frame::new()
            .stroke(Stroke::NONE)
            .inner_margin(Margin::symmetric(0, 6));
    }
    Frame::new()
        .fill(t.c.input_bg)
        .corner_radius(t.s.radius)
        .inner_margin(12)
}

fn header(ui: &mut Ui, t: &Tokens, at: usize) {
    let step = &STEPS[at];
    Panel::top("head")
        .resizable(false)
        .show_separator_line(false)
        .frame(Frame::new().fill(t.c.bg).inner_margin(t.s.head_pad))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 4.0;
            let (weight, spacing, height) = if t.classic() {
                (Weight::Regular, 0.0, 1.35)
            } else {
                (Weight::Semibold, -0.01, 1.25)
            };
            let format = TextFormat {
                font_id: font(weight, t.s.h1),
                color: t.c.text,
                extra_letter_spacing: spacing * t.s.h1,
                line_height: Some(height * t.s.h1),
                ..TextFormat::default()
            };
            ui.horizontal(|ui| {
                ui.label(LayoutJob::single_section(step.title.to_owned(), format));
            });
            if !step.blurb.is_empty() {
                ui.scope(|ui| {
                    ui.set_max_width(600.0);
                    widgets::paragraph(ui, step.blurb, Weight::Regular, t.s.rem, t.c.muted, 1.5);
                });
            }
            if !t.classic() {
                ui.add_space(8.0);
                let (rect, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
                ui.painter().rect_filled(rect, 0.0, t.c.line);
            }
        });
}

/// One step in the sidebar: its number, or a tick when done, its title and a hint.
fn step_button(ui: &mut Ui, at: usize, step: &Step, on: bool, done: bool) -> egui::Response {
    let t = tokens(ui.ctx());
    if !t.classic() {
        return modern_step(ui, &t, at, step.title, on, done);
    }
    let wrap = ui.available_width() - 24.0 - t.s.dot - 12.0;
    let (title_color, hint_color) = match (t.classic(), on) {
        (true, _) => (t.c.text, t.c.muted),
        (false, true) => (t.c.accent, t.c.muted),
        (false, false) => (t.c.muted, t.c.muted),
    };
    let galley = |text: &str, weight, size, color: Color32| {
        let format = TextFormat {
            font_id: font(weight, size),
            color,
            // Classic marks the step that is open with an underline.
            underline: if t.classic() && on {
                Stroke::new(1.0, color)
            } else {
                Stroke::NONE
            },
            ..TextFormat::default()
        };
        let mut job = LayoutJob::single_section(text.to_owned(), format);
        job.wrap.max_width = wrap;
        ui.painter().layout_job(job)
    };
    let title = galley(step.title, Weight::Semibold, t.s.step_title, title_color);
    let hint = galley(step.hint, Weight::Regular, t.s.step_hint, hint_color);
    let text_height = title.size().y + hint.size().y;
    let height = (text_height + 16.0).max(t.s.step_height);
    let (rect, response) =
        ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::click());
    response.widget_info(|| {
        let name = if done {
            format!("{} (done)", step.title)
        } else {
            step.title.to_owned()
        };
        WidgetInfo::selected(Role::Button, true, on, name)
    });
    let painter = ui.painter();
    if t.classic() {
        painter.rect_filled(rect, 0.0, if on { t.c.pushed } else { t.c.panel });
        widgets::bevel(ui, rect, if on { Bevel::Pressed } else { Bevel::Raised });
    } else if on {
        painter.rect_filled(rect, t.s.radius, t.c.accent_soft);
    } else if response.hovered() {
        painter.rect_filled(rect, t.s.radius, t.c.soft);
    }
    let dot = Rect::from_center_size(
        pos2(rect.left() + 12.0 + t.s.dot / 2.0, rect.center().y),
        vec2(t.s.dot, t.s.dot),
    );
    paint_dot(ui, &t, dot, at, on, done);
    let at = pos2(dot.right() + 12.0, rect.center().y - text_height / 2.0);
    let below = at + vec2(0.0, title.size().y);
    ui.painter().galley(at, title, title_color);
    ui.painter().galley(below, hint, hint_color);
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            t.s.radius,
            Stroke::new(2.0, t.c.accent),
            StrokeKind::Inside,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The small heading above a group of steps: PROFILE, WRITE.
fn group_title(ui: &mut Ui, t: &Tokens, text: &str) {
    ui.add_space(6.0);
    let job = LayoutJob::single_section(
        text.to_owned(),
        TextFormat {
            font_id: font(Weight::Bold, 11.0),
            color: t.c.muted,
            extra_letter_spacing: 0.66,
            ..TextFormat::default()
        },
    );
    let galley = ui.painter().layout_job(job);
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 22.0), Sense::hover());
    ui.painter().galley(
        pos2(rect.left() + 10.0, rect.bottom() - 4.0 - galley.size().y),
        galley,
        t.c.muted,
    );
}

/// The brand row at the top of the Modern sidebar, with the line under it.
fn brand_row(ui: &mut Ui, t: &Tokens) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 40.0), Sense::hover());
    let mut text_left = rect.left() + 6.0;
    if let Some(logo) = logo(ui) {
        let side = 26.0;
        let at = Rect::from_min_size(
            pos2(rect.left() + 6.0, rect.center().y - side / 2.0),
            vec2(side, side),
        );
        let whole = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
        ui.painter().image(logo.id(), at, whole, Color32::WHITE);
        text_left = at.right() + 8.0;
    }
    ui.painter().text(
        pos2(text_left, rect.center().y),
        egui::Align2::LEFT_CENTER,
        "Keeper Forge",
        font(Weight::Semibold, 15.0),
        t.c.text,
    );
    ui.painter()
        .hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, t.c.line));
    ui.add_space(4.0);
}

/// The Contest Keeper icon, the picture of the window icon, made into a texture once.
fn logo(ui: &Ui) -> Option<egui::TextureHandle> {
    let ctx = ui.ctx();
    let key = ui.make_persistent_id("keeper-logo");
    if let Some(found) = ctx.data(|data| data.get_temp::<egui::TextureHandle>(key)) {
        return Some(found);
    }
    let icon = crate::icon()?;
    let size = [icon.width as usize, icon.height as usize];
    let picture = egui::ColorImage::from_rgba_unmultiplied(size, &icon.rgba);
    let texture = ctx.load_texture("keeper-logo", picture, egui::TextureOptions::LINEAR);
    ctx.data_mut(|data| data.insert_temp(key, texture.clone()));
    Some(texture)
}

/// One step of the Modern sidebar: a numbered circle and the title, 34 points high.
fn modern_step(
    ui: &mut Ui,
    t: &Tokens,
    at: usize,
    title: &str,
    on: bool,
    done: bool,
) -> egui::Response {
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    response.widget_info(|| {
        let name = if done {
            format!("{title} (done)")
        } else {
            title.to_owned()
        };
        WidgetInfo::selected(Role::Button, true, on, name)
    });
    if on {
        ui.painter().rect_filled(rect, t.s.radius, t.c.accent_soft);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, t.s.radius, t.c.soft);
    }
    let dot = Rect::from_center_size(pos2(rect.left() + 20.0, rect.center().y), vec2(20.0, 20.0));
    let c = dot.center();
    if on {
        ui.painter().circle_filled(c, 10.0, t.c.accent);
    } else {
        ui.painter()
            .circle_stroke(c, 9.5, Stroke::new(1.0, t.c.line_strong));
    }
    if done {
        let ink = if on { t.c.accent_text } else { t.c.ok };
        ui.painter().add(egui::Shape::line(
            vec![
                c + vec2(-4.0, 0.0),
                c + vec2(-1.2, 3.0),
                c + vec2(4.2, -3.0),
            ],
            Stroke::new(1.6, ink),
        ));
    } else {
        ui.painter().text(
            c,
            egui::Align2::CENTER_CENTER,
            at + 1,
            font(Weight::Semibold, 12.0),
            if on { t.c.accent_text } else { t.c.muted },
        );
    }
    ui.painter().text(
        pos2(dot.right() + 10.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        font(
            if on {
                Weight::Semibold
            } else {
                Weight::Regular
            },
            14.0,
        ),
        if on { t.c.selected_text } else { t.c.text },
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            t.s.radius,
            Stroke::new(2.0, t.c.accent),
            StrokeKind::Inside,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// "Add sticks to Hub", above "Retire old sticks". It opens signed out too, to show what waits.
fn add_row(ui: &mut Ui, on: bool) -> egui::Response {
    let t = tokens(ui.ctx());
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::click());
    response.widget_info(|| WidgetInfo::selected(Role::Button, true, on, "Add sticks to Hub"));
    ui.painter()
        .hline(rect.x_range(), rect.top() - 6.0, Stroke::new(1.0, t.c.line));
    if on {
        ui.painter().rect_filled(rect, t.s.radius, t.c.accent_soft);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, t.s.radius, t.c.soft);
    }
    let ink = if on { t.c.selected_text } else { t.c.text };
    // A plus.
    let c = pos2(rect.left() + 20.0, rect.center().y);
    let stroke = Stroke::new(1.5, ink);
    ui.painter()
        .line_segment([c - vec2(6.0, 0.0), c + vec2(6.0, 0.0)], stroke);
    ui.painter()
        .line_segment([c - vec2(0.0, 6.0), c + vec2(0.0, 6.0)], stroke);
    let weight = if on {
        Weight::Semibold
    } else {
        Weight::Regular
    };
    ui.painter().text(
        pos2(rect.left() + 40.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        "Add sticks to Hub",
        font(weight, 14.0),
        ink,
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            t.s.radius,
            Stroke::new(2.0, t.c.accent),
            StrokeKind::Inside,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// "Retire old sticks", pinned to the bottom of the Modern sidebar. It needs the Hub, and says so.
fn retire_row(ui: &mut Ui, on: bool, signed_in: bool) -> egui::Response {
    let t = tokens(ui.ctx());
    let sense = if signed_in {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, response) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), sense);
    response.widget_info(|| WidgetInfo::selected(Role::Button, signed_in, on, "Retire old sticks"));
    ui.painter()
        .hline(rect.x_range(), rect.top() - 6.0, Stroke::new(1.0, t.c.line));
    if on {
        ui.painter().rect_filled(rect, t.s.radius, t.c.accent_soft);
    } else if signed_in && response.hovered() {
        ui.painter().rect_filled(rect, t.s.radius, t.c.soft);
    }
    let ink = if !signed_in {
        t.c.disabled
    } else if on {
        t.c.selected_text
    } else {
        t.c.text
    };
    // A small archive box: lid and body.
    let c = pos2(rect.left() + 20.0, rect.center().y);
    let stroke = Stroke::new(1.5, ink);
    ui.painter().rect_stroke(
        Rect::from_center_size(c + vec2(0.0, -4.0), vec2(14.0, 4.0)),
        1.0,
        stroke,
        StrokeKind::Inside,
    );
    ui.painter().rect_stroke(
        Rect::from_min_max(c + vec2(-6.0, -2.0), c + vec2(6.0, 7.0)),
        1.0,
        stroke,
        StrokeKind::Inside,
    );
    ui.painter().text(
        pos2(rect.left() + 40.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        "Retire old sticks",
        font(
            if on {
                Weight::Semibold
            } else {
                Weight::Regular
            },
            14.0,
        ),
        ink,
    );
    if response.has_focus() {
        ui.painter().rect_stroke(
            rect,
            t.s.radius,
            Stroke::new(2.0, t.c.accent),
            StrokeKind::Inside,
        );
    }
    let response = if signed_in {
        response
    } else {
        response.on_hover_text("Please sign in to the Hub to retire old sticks.")
    };
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn paint_dot(ui: &Ui, t: &Tokens, dot: Rect, at: usize, on: bool, done: bool) {
    // The step that is open wins over done in modern; classic shows done in both.
    let (fill, ink) = match (on, done) {
        (_, true) if t.classic() => (t.c.input_bg, t.c.ok),
        // Open and done: the tick stays in the done colour, as the style sheets cascade.
        (true, true) => (t.c.accent, t.c.ok),
        (true, false) => (t.c.accent, t.c.accent_text),
        (false, true) => (t.c.ok_bg, t.c.ok),
        (false, false) if t.classic() => (t.c.input_bg, t.c.text),
        (false, false) => (t.c.soft, t.c.muted),
    };
    if t.classic() {
        ui.painter().rect_filled(dot, 0.0, fill);
        widgets::bevel(ui, dot, Bevel::Thin);
    } else {
        ui.painter()
            .circle_filled(dot.center(), dot.width() / 2.0, fill);
    }
    if done {
        let c = dot.center();
        ui.painter().add(egui::Shape::line(
            vec![
                c + vec2(-4.0, 0.0),
                c + vec2(-1.2, 3.0),
                c + vec2(4.2, -3.0),
            ],
            Stroke::new(1.8, ink),
        ));
    } else {
        ui.painter().text(
            dot.center(),
            egui::Align2::CENTER_CENTER,
            at + 1,
            font(Weight::Semibold, t.rem(0.8)),
            ink,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_close_request_is_refused_only_while_something_runs() {
        for busy in [true, false] {
            let mut forge = Forge::sample();
            forge.state.busy = busy;
            let mut input = egui::RawInput::default();
            let root = input.viewports.entry(egui::ViewportId::ROOT).or_default();
            root.events.push(egui::ViewportEvent::Close);
            let mut output =
                egui::Context::default().run_ui(input, |ui| forge.hold_close(ui.ctx()));
            output.textures_delta.clear();
            let refused = output.viewport_output[&egui::ViewportId::ROOT]
                .commands
                .contains(&egui::ViewportCommand::CancelClose);
            assert_eq!(refused, busy);
        }
    }

    #[test]
    fn leaving_the_profile_saves_it_and_a_profile_with_problems_stays() {
        let data = tempfile::tempdir().expect("folder");
        let mut forge = Forge::sample();
        forge.state = AppState::load(Some(data.path().to_owned()));
        forge
            .state
            .profile
            .as_mut()
            .expect("profile")
            .settings
            .branding
            .bookmarks
            .push(ck_protocol::Bookmark {
                title: String::new(),
                url: String::new(),
            });
        forge.go(MAKE, &egui::Context::default());
        assert_eq!(forge.step, CONTEST);
        assert!(forge.leave_failure.contains("problems"));
        forge
            .state
            .profile
            .as_mut()
            .expect("profile")
            .settings
            .branding
            .bookmarks
            .pop();
        forge.go(MAKE, &egui::Context::default());
        assert_eq!(forge.step, MAKE);
        assert!(forge.leave_failure.is_empty() && !forge.state.is_unsaved());
        assert!(forge.state.profile_path.is_some());
        forge.go(CONTEST, &egui::Context::default());
        assert_eq!(forge.step, CONTEST);
        // A broken profile does not keep the admin from retiring sticks.
        forge
            .state
            .profile
            .as_mut()
            .expect("profile")
            .settings
            .branding
            .bookmarks
            .push(ck_protocol::Bookmark {
                title: String::new(),
                url: String::new(),
            });
        forge.go(RETIRE, &egui::Context::default());
        assert_eq!(forge.step, RETIRE);
        // Make writes from the saved file, so coming back to it saves first.
        forge.go(MAKE, &egui::Context::default());
        assert_eq!(forge.step, RETIRE);
        assert!(forge.leave_failure.contains("problems"));
        // The page with the field to fix stays reachable.
        forge.go(CONNECTIVITY, &egui::Context::default());
        assert_eq!(forge.step, CONNECTIVITY);
        forge.go(RECORDING, &egui::Context::default());
        assert_eq!(forge.step, RECORDING);
    }

    #[test]
    fn the_steps_of_the_design_come_first_and_in_order() {
        let titles: Vec<_> = STEPS.iter().map(|step| step.title).collect();
        assert_eq!(STEPS.len(), ADD + 1);
        assert_eq!(
            [
                titles[CONTEST],
                titles[BRANDING],
                titles[CONNECTIVITY],
                titles[RECORDING]
            ],
            ["Contest", "Branding", "Network", "Screen recording"]
        );
        assert_eq!(
            [titles[MAKE], titles[STICKS], titles[WRITE], titles[RETIRE]],
            [
                "Base image",
                "Sticks to write",
                "Review and write",
                "Retire old sticks"
            ]
        );
    }
}
