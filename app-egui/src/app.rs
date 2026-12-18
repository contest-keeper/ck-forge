//! The window: a sidebar of steps and the page beside it, with its title above and the way on
//! below. The rules are those of `App.svelte` of the earlier web window.

use eframe::egui::{
    self, Color32, Frame, Margin, Panel, Rect, Role, ScrollArea, Sense, Stroke, StrokeKind,
    TextFormat, Ui, WidgetInfo, pos2, text::LayoutJob, vec2,
};

use crate::chrome;
use crate::side::{hub_sign_in, settings, update_prompt};
use crate::state::AppState;
use crate::theme::{self, Tokens, Weight, font, tokens};
use crate::widgets::{self, Bevel, Tone};
use crate::{contest, make};

mod shell;

const SIDEBAR: f32 = 248.0;

struct Step {
    title: &'static str,
    hint: &'static str,
}

const STEPS: [Step; 12] = [
    Step {
        title: "Contest and profile",
        hint: "Choose the contest and its settings",
    },
    Step {
        title: "Base image",
        hint: "The Keeper OS image to write",
    },
    Step {
        title: "Sticks to write",
        hint: "Find the USB sticks",
    },
    Step {
        title: "Erase and write",
        hint: "Review, confirm, write",
    },
    Step {
        title: "Profiles",
        hint: "Saved profiles",
    },
    Step {
        title: "Images",
        hint: "Base images",
    },
    Step {
        title: "Files",
        hint: "Files the Hub offers for sticks",
    },
    Step {
        title: "Add sticks to Hub",
        hint: "Sticks written while offline",
    },
    Step {
        title: "Retire old sticks",
        hint: "Old keys of rewritten sticks",
    },
    Step {
        title: "Check stick",
        hint: "Compare a stick against its image",
    },
    Step {
        title: "Profile",
        hint: "",
    },
    Step {
        title: "Settings",
        hint: "",
    },
];

/// The four steps that make a stick, in order; the first is choosing the profile.
pub const PROFILE: usize = 0;
pub const MAKE: usize = 1;
pub const STICKS: usize = 2;
pub const WRITE: usize = 3;
/// The library pages and the pages of the "Other" group, reached from the sidebar.
pub const PROFILES: usize = 4;
pub const IMAGES: usize = 5;
pub const FILES: usize = 6;
pub const ADD: usize = 7;
pub const RETIRE: usize = 8;
pub const CHECK: usize = 9;
/// The profile editor, with its tabs, and the settings; opened from other pages.
pub const EDIT: usize = 10;
pub const SETTINGS: usize = 11;

pub struct Forge {
    pub state: AppState,
    pub step: usize,
    /// Why Continue stayed on the profile.
    pub leave_failure: String,
    pub contest: contest::Page,
    pub files: contest::Library,
    pub make: make::Page,
    pub hub: hub_sign_in::Screen,
    pub settings: settings::Panel,
    pub update: update_prompt::Banner,
    /// A close was refused because something was running.
    close_refused: bool,
    /// Where Back returns from the pages beside the steps.
    before_retire: Option<usize>,
    /// The tab of the profile editor.
    pub tab: contest::Tab,
    /// The page the editor was opened from, where its back arrow returns.
    pub edit_from: usize,
    /// The page "Settings · Advanced" is open.
    pub settings_advanced: bool,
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
            step: PROFILE,
            leave_failure: String::new(),
            contest: contest::Page::default(),
            files: contest::Library::default(),
            make: make::Page::default(),
            hub,
            settings: settings::Panel::default(),
            update,
            close_refused: false,
            before_retire: None,
            tab: contest::Tab::General,
            edit_from: PROFILE,
            settings_advanced: false,
        }
    }

    /// Moves to a step. The profile is saved once, in the Forge folder when it has no file yet, and
    /// synced to the Hub, when the move goes on from an editing page or reaches Make, which writes
    /// sticks from the file. A profile with problems stays where it is, and the problems are shown.
    /// Retiring needs the Hub only, so a broken profile does not stand in its way.
    fn go(&mut self, target: usize, ctx: &egui::Context) {
        self.settings_advanced = false;
        self.leave_failure.clear();
        let making = |at: usize| (MAKE..=WRITE).contains(&at);
        // Leaving the editor, or reaching the make steps from outside them, saves: Make writes
        // from the saved file.
        let saves = (making(target) && !making(self.step))
            || (self.step == EDIT && target != EDIT && self.state.has_edits());
        if saves {
            match self.state.save_profile() {
                Ok(path) => {
                    self.make.profile_saved(ctx);
                    self.contest.sync_hub(ctx, &mut self.state, path);
                }
                Err(why) => {
                    self.leave_failure = why;
                    // Between the editing pages the move goes on, so the page that holds the
                    // field to correct stays reachable; Make needs the saved file.
                    if making(target) {
                        return;
                    }
                }
            }
        }
        if self.step == RETIRE && target != RETIRE {
            self.make.leave_retire();
        }
        // Back at the first step from outside the editor: the next stick's setup begins.
        if target == PROFILE && self.step != PROFILE && self.step != EDIT {
            self.make.new_setup(&mut self.state);
        }
        if target == ADD && self.step != ADD {
            self.make.enter_add();
        }
        if target == CHECK && self.step != CHECK {
            self.make.enter_check(ctx);
        }
        if target >= PROFILES {
            if self.step < PROFILES {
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

    /// Whether a step of "Make a stick" is really done. Both sidebars use this one rule.
    fn step_done(&self, at: usize) -> bool {
        match at {
            // Not while the profile has edits that are not saved or has problems: it is not complete.
            PROFILE => {
                self.state.profile_path.is_some()
                    && !self.state.pick.contest.name.trim().is_empty()
                    && !self.state.is_unsaved()
                    && self
                        .state
                        .profile
                        .as_ref()
                        .is_some_and(|profile| profile.problems().is_empty())
            }
            MAKE => self.make.image_ready(),
            STICKS => self.make.chosen_sticks() > 0,
            WRITE => self.state.written,
            _ => false,
        }
    }

    /// The contest comes first: choosing it selects its default profile.
    fn contest_first(&mut self, ui: &mut Ui) {
        let contests = self.contest.hub_contests();
        let idle = !self.make.writing();
        if make::contest_pick::contest(ui, &mut self.state.pick, contests, idle)
            && let Some(id) = self.state.pick.contest.default_profile_id.clone()
        {
            self.contest.use_default(ui.ctx(), &mut self.state, &id);
        }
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
        self.files.poll(&ctx, &self.state);
        self.make.poll(&ctx, &mut self.state);
        if self.make.take_started() {
            self.step = WRITE;
        }
        self.hub.poll(&ctx, &mut self.state);
        self.hold_close(&ctx);
        // The dialog takes the input only from its second frame on. So the first frame draws
        // nothing else that a click or a key could still act on.
        if self.update.appearing() {
            self.update.show(&ctx, &mut self.state);
            ctx.request_repaint();
            return;
        }

        let t = tokens(&ctx);
        ui.painter().rect_filled(ui.max_rect(), 0.0, t.c.bg);
        let window = ui.available_rect_before_wrap();
        if chrome::controls() == chrome::Controls::Strip {
            chrome::strip(
                ui,
                &t,
                if t.classic() {
                    SIDEBAR
                } else {
                    shell::SIDEBAR_MODERN
                },
            );
            chrome::edge_resize(&ctx);
        }
        if t.classic() {
            self.sidebar(ui, &t);
        } else {
            self.sidebar_modern(ui, &t);
        }
        if self.step <= WRITE || (self.step == EDIT && self.edit_from == PROFILE) {
            self.foot_modern(ui, &t);
        }
        self.head_modern(ui, &t);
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

    /// The Classic sidebar: every page as a bevelled button.
    fn sidebar(&mut self, ui: &mut Ui, t: &Tokens) {
        let shown = Panel::left("side")
            .exact_size(SIDEBAR)
            .resizable(false)
            .show_separator_line(false)
            .frame(
                Frame::new()
                    .fill(t.c.side_bg)
                    .inner_margin(Margin::symmetric(14, 20)),
            )
            .show(ui, |ui| {
                let foot = Panel::bottom("side-foot")
                    .resizable(false)
                    .show_separator_line(false)
                    .frame(side_foot_frame(t))
                    .show(ui, |ui| self.side_foot(ui, t));
                ScrollArea::vertical()
                    .id_salt("side-nav-classic")
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 4.0;
                        for (at, step) in STEPS.iter().enumerate().take(EDIT) {
                            let done = self.step_done(at);
                            if step_button(ui, at, step, at == self.step, done).clicked() {
                                self.go(at, ui.ctx());
                            }
                        }
                    });
                foot.response.rect
            });
        widgets::bevel(ui, shown.inner, Bevel::Sunken);
        let rect = shown.response.rect;
        ui.painter().rect_filled(
            Rect::from_min_size(pos2(rect.right(), rect.top()), vec2(1.0, rect.height())),
            0.0,
            t.c.edge_hi,
        );
    }

    /// Sign-in, the profile's name and the settings (`.side-foot`).
    fn side_foot(&mut self, ui: &mut Ui, t: &Tokens) {
        ui.set_width(ui.available_width());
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

    /// Whether the footer has a status or error line to show above the navigation buttons.
    fn has_footer_message(&self, t: &Tokens) -> bool {
        self.close_refused
            || !self.leave_failure.is_empty()
            || (self.step == PROFILE && t.classic())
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
            ScrollArea::vertical()
                .id_salt("leave")
                .max_height(120.0)
                .show(ui, |ui| {
                    widgets::note(ui, Tone::Error, &self.leave_failure);
                });
        } else if self.step == PROFILE && t.classic() {
            let text = match &self.state.profile_path {
                None => "Not saved yet. Selecting Continue will save it.".to_owned(),
                Some(_) if self.state.is_unsaved() => {
                    "You have unsaved changes. Selecting Continue will save them.".to_owned()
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
            MAKE | IMAGES | STICKS | WRITE => notices.extend(self.make.notices(false)),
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
                                PROFILE | PROFILES => {
                                    if self.step == PROFILE {
                                        self.contest_first(ui);
                                    }
                                    let ask = self.contest.show_pick(
                                        ui,
                                        &mut self.state,
                                        self.step == PROFILES,
                                    );
                                    self.after_pick(ask, ui.ctx());
                                }
                                EDIT => {
                                    let ask = self.contest.show_editor(
                                        ui,
                                        &mut self.state,
                                        &mut self.tab,
                                        &mut self.files,
                                    );
                                    self.after_pick(ask, ui.ctx());
                                }
                                MAKE | IMAGES => {
                                    self.make.show_image(ui, &mut self.state);
                                    if self.step == MAKE && !self.make.is_building() {
                                        let ctx = ui.ctx().clone();
                                        self.files.picker(ui, &self.state, &ctx);
                                    }
                                }
                                STICKS => self.make.show_sticks(ui, &mut self.state),
                                WRITE => self.make.show_write(ui, &mut self.state),
                                FILES => self.files.show(ui, &self.state),
                                RETIRE => self.make.show_retire(ui, &self.state),
                                CHECK => self.make.show_check(ui, &self.state),
                                SETTINGS => self.settings_page(ui, t),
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

/// One step in the sidebar: its number, or a tick when done, its title and a hint.
fn step_button(ui: &mut Ui, at: usize, step: &Step, on: bool, done: bool) -> egui::Response {
    let t = tokens(ui.ctx());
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

    fn profile(forge: &mut Forge) -> &mut ck_admin_core::Profile {
        forge.state.profile.as_mut().expect("profile")
    }

    #[test]
    fn leaving_the_profile_saves_it_and_a_profile_with_problems_stays() {
        let data = tempfile::tempdir().expect("folder");
        let mut forge = Forge::sample();
        forge.state = AppState::load(Some(data.path().to_owned()));
        let bookmark = || ck_protocol::Bookmark {
            title: String::new(),
            url: String::new(),
        };
        profile(&mut forge)
            .settings
            .branding
            .bookmarks
            .push(bookmark());
        forge.go(MAKE, &egui::Context::default());
        assert_eq!(forge.step, PROFILE);
        assert!(forge.leave_failure.contains("problems"));
        profile(&mut forge).settings.branding.bookmarks.pop();
        forge.go(MAKE, &egui::Context::default());
        assert_eq!(forge.step, MAKE);
        assert!(forge.leave_failure.is_empty() && !forge.state.is_unsaved());
        assert!(forge.state.profile_path.is_some());
        forge.go(PROFILE, &egui::Context::default());
        // A broken profile does not keep the admin from retiring sticks.
        profile(&mut forge)
            .settings
            .branding
            .bookmarks
            .push(bookmark());
        forge.go(RETIRE, &egui::Context::default());
        assert_eq!(forge.step, RETIRE);
        // Make writes from the saved file, so coming back to it saves first.
        forge.go(MAKE, &egui::Context::default());
        assert_eq!(forge.step, RETIRE);
        assert!(forge.leave_failure.contains("problems"));
        // The editor with the field to fix stays reachable, and leaving it saves nothing broken.
        forge.go(EDIT, &egui::Context::default());
        assert_eq!(forge.step, EDIT);
        forge.go(PROFILES, &egui::Context::default());
        assert_eq!(forge.step, PROFILES);
        assert!(forge.leave_failure.contains("problems"));
    }

    #[test]
    fn the_editor_starts_at_the_first_sub_step_and_saves_back_to_where_it_came_from() {
        let ctx = egui::Context::default();
        for from in [PROFILE, PROFILES] {
            let data = tempfile::tempdir().expect("folder");
            let mut forge = Forge::sample();
            forge.state = AppState::load(Some(data.path().to_owned()));
            forge.go(from, &ctx);
            forge.tab = contest::Tab::Advanced;
            forge.open_editor(&ctx);
            assert!(forge.step == EDIT && forge.tab == contest::Tab::General);
            forge.save_and_leave_editor(&ctx);
            assert_eq!(forge.step, from);
            assert!(forge.state.profile_path.is_some());
        }
    }

    #[test]
    fn a_step_is_checked_only_when_it_is_really_done() {
        let data = tempfile::tempdir().expect("folder");
        let mut forge = Forge::sample();
        forge.state = AppState::load(Some(data.path().to_owned()));
        let done = |forge: &Forge| [PROFILE, MAKE, STICKS, WRITE].map(|at| forge.step_done(at));
        // A new window has nothing done, the base image included.
        assert_eq!(done(&forge), [false; 4]);
        // The profile counts once it is saved and a contest is chosen.
        forge.state.pick.contest.name = "RCPC".to_owned();
        assert!(!forge.step_done(PROFILE));
        forge.state.save_profile().expect("saved");
        assert!(forge.step_done(PROFILE));
        // An edit that is not saved yet takes the check away until the profile is saved again.
        if let Some(profile) = &mut forge.state.profile {
            "Edited".clone_into(&mut profile.name);
        }
        assert!(!forge.step_done(PROFILE));
        forge.state.save_profile().expect("saved");
        assert!(forge.step_done(PROFILE));
        // The checks do not depend on the page that is open.
        forge.step = PROFILES;
        assert_eq!(done(&forge), [true, false, false, false]);
        let image = data.path().join("keeper.img");
        forge.state.set_base_path(Some(image.clone()));
        // The file is not there: the step is not done, whatever the page shows.
        forge.make.poll(&egui::Context::default(), &mut forge.state);
        assert!(!forge.step_done(MAKE));
        std::fs::write(&image, b"image").expect("image");
        forge.make.poll(&egui::Context::default(), &mut forge.state);
        assert!(forge.step_done(MAKE));
        forge.state.written = true;
        assert!(forge.step_done(WRITE));
    }

    #[test]
    fn the_steps_of_the_design_come_first_and_in_order() {
        let titles: Vec<_> = STEPS.iter().map(|step| step.title).collect();
        assert_eq!(STEPS.len(), SETTINGS + 1);
        assert_eq!(
            [titles[PROFILE], titles[MAKE], titles[STICKS], titles[WRITE]],
            [
                "Contest and profile",
                "Base image",
                "Sticks to write",
                "Erase and write"
            ]
        );
        assert_eq!(
            [titles[PROFILES], titles[IMAGES], titles[FILES]],
            ["Profiles", "Images", "Files"]
        );
        assert_eq!(
            [titles[ADD], titles[RETIRE], titles[CHECK]],
            ["Add sticks to Hub", "Retire old sticks", "Check stick"]
        );
    }
}
