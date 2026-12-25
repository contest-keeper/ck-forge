//! The pages of the profile: the list to choose from, the editor with its tabs, and what a row's
//! action does.

use eframe::egui::{self, Align, Layout, Sense, Stroke, Ui, vec2};

use super::{
    Click, Entry, PendingDiscard, RowAction, Screen, checked, is_open, merged, scope_of, summary,
};
use crate::contest::{Ask, Library, Tab, forms};
use crate::i18n::{tr, trf, trn};
use crate::kit::{self, Icon, ListRow, Pick};
use crate::state::AppState;
use crate::theme::{Weight, font, tokens};
use crate::widgets::{self, Btn, Tone};

/// Rows of the list shown before "+n more".
const SHOWN: usize = 4;
/// The summary lines shown before "+n more".
const SUMMARY: usize = 5;
const SUMMARY_WIDTH: f32 = 250.0;

const TABS: [(Tab, &str, Icon); 6] = [
    (Tab::General, "profile.tab_general", Icon::Document),
    (Tab::Network, "profile.tab_network", Icon::External),
    (Tab::Bookmarks, "profile.bookmarks", Icon::Document),
    (Tab::Recording, "profile.screen_recording", Icon::Disc),
    (Tab::Devices, "profile.tab_devices", Icon::Usb),
    (Tab::Advanced, "profile.tab_advanced", Icon::Gear),
];

/// The lines of the summary that come first, in this order; the rest follow under "+n more".
const FIRST: [&str; 3] = [
    "profile.wifi",
    "profile.screen_recording",
    "profile.allowed_sites",
];

fn kept_text(entry: &Entry) -> &'static str {
    match (&entry.file, &entry.hub_id) {
        (Some(_), Some(_)) => tr("profile.kept_both"),
        (Some(_), None) => tr("profile.kept_local"),
        (None, _) => tr("profile.kept_hub"),
    }
}

impl Screen {
    /// How many saved profiles there are, for the sidebar.
    pub fn count(&self) -> Option<usize> {
        let count = merged(&self.local, self.hub_profiles.as_deref()).len();
        (count > 0).then_some(count)
    }

    /// Opens the contest's default profile, when the Hub lists it and it is not open already.
    pub fn use_default(&mut self, ctx: &egui::Context, state: &mut AppState, hub_id: &str) {
        let entries = merged(&self.local, self.hub_profiles.as_deref());
        if let Some(entry) = entries
            .into_iter()
            .find(|entry| entry.hub_id.as_deref() == Some(hub_id))
            && !is_open(state, &entry)
        {
            self.apply(ctx, state, entry, false, RowAction::Open);
        }
    }

    pub fn refresh_hub(&mut self, ctx: &egui::Context) {
        self.clear_messages();
        self.hub.list(ctx);
    }

    /// Starts a new profile. False while the admin is asked about edits that would be lost.
    pub fn start_new(&mut self, state: &mut AppState) -> bool {
        self.new_profile(state);
        self.pending_discard.is_none()
    }

    /// The page "Profile" of the steps, and the library page "Profiles": a list and the summary of
    /// the chosen one.
    pub fn show_pick(&mut self, ui: &mut Ui, state: &mut AppState, library: bool) -> Option<Ask> {
        // A request to the Hub is running: nothing here can change until it has ended.
        if self.hub.busy() {
            ui.disable();
        }
        self.follow(ui.ctx(), state);
        let entries = merged(&self.local, self.hub_profiles.as_deref());
        let mut ask = None;
        let mut picked = None;
        let width = ui.available_width();
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 16.0;
            let list = width - SUMMARY_WIDTH - 16.0;
            ui.allocate_ui_with_layout(vec2(list, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(list);
                picked = self.list(ui, state, &entries, library);
            });
            ui.allocate_ui_with_layout(
                vec2(SUMMARY_WIDTH, 0.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(SUMMARY_WIDTH);
                    ask = self.summary(ui, state);
                },
            );
        });
        if let Some((at, click)) = picked
            && let Some(entry) = entries.into_iter().nth(at)
        {
            let here = is_open(state, &entry);
            match click {
                Click::Row(action) => self.apply(ui.ctx(), state, entry, here, action),
                Click::Delete => self.confirm_delete = Some((entry.file, entry.hub_id)),
                Click::Edit => ask = self.edit_entry(ui.ctx(), state, entry, here),
            }
        }
        self.delete_question(ui.ctx(), state);
        if let Some(Ask::Edit) = self.discard_question(ui.ctx(), state) {
            ask = Some(Ask::Edit);
        }
        ask
    }

    /// A row's Edit: the editor for that profile, opened as the summary's Edit does, after the
    /// admin agrees to drop edits that were not saved. A profile only on the Hub is downloaded first.
    fn edit_entry(
        &mut self,
        ctx: &egui::Context,
        state: &mut AppState,
        entry: Entry,
        here: bool,
    ) -> Option<Ask> {
        match (here, entry.file.clone()) {
            (true, _) => Some(Ask::Edit),
            (false, Some(path)) if state.has_edits() || self.typed.has_wifi_password() => {
                self.pending_discard = Some(PendingDiscard::Edit(path));
                None
            }
            (false, Some(path)) => {
                self.open(state, path.clone());
                (state.profile_path.as_ref() == Some(&path)).then_some(Ask::Edit)
            }
            (false, None) => {
                self.apply(ctx, state, entry, false, RowAction::Open);
                None
            }
        }
    }

    fn list(
        &mut self,
        ui: &mut Ui,
        state: &AppState,
        entries: &[Entry],
        library: bool,
    ) -> Option<(usize, Click)> {
        let mut picked = None;
        if entries.is_empty() {
            let text = if state.hub_email.is_some() {
                tr("profile.empty")
            } else {
                tr("profile.empty_signed_out")
            };
            kit::group(ui, |ui| {
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    widgets::hint(ui, text);
                });
                ui.add_space(6.0);
            });
            return None;
        }
        // The open profile stays in view even when it is past the first rows.
        let open = entries.iter().position(|entry| is_open(state, entry));
        let limit = if self.show_all { entries.len() } else { SHOWN };
        kit::group(ui, |ui| {
            let mut first = true;
            for (at, entry) in entries.iter().enumerate() {
                if at >= limit && Some(at) != open {
                    continue;
                }
                if !first {
                    kit::row_line(ui);
                }
                first = false;
                let here = open == Some(at);
                let mut row = ListRow::new(&entry.name, kept_text(entry)).selected(here);
                // The library page lists the profiles plainly, as the design has them.
                if !library {
                    row = row.pick(Pick::Radio);
                }
                let (response, ()) = row.show(ui, |ui| {
                    // The library page's actions, from the right edge in.
                    if library {
                        if kit::icon_button(ui, Icon::Trash, tr("profile.delete")).clicked() {
                            picked = Some((at, Click::Delete));
                        }
                        if Btn::new(tr("common.edit")).small().show(ui).clicked() {
                            picked = Some((at, Click::Edit));
                        }
                    }
                    // The profile the contest chosen for the next write starts from.
                    if entry.hub_id.is_some()
                        && entry.hub_id == state.pick.contest.default_profile_id
                    {
                        widgets::pill(ui, Tone::Info, tr("profile.suggested"));
                    }
                    if !entry.default_for.is_empty() {
                        widgets::pill(ui, Tone::Info, tr("profile.default"));
                    }
                });
                if response.clicked() && !here {
                    picked = Some((at, Click::Row(RowAction::Open)));
                }
            }
            if entries.len() > limit {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    let more = trf("profile.more", &[("count", &(entries.len() - limit))]);
                    if link(ui, &more).clicked() {
                        self.show_all = true;
                    }
                });
            }
        });
        picked
    }

    /// The summary of the open profile, with Edit and Open from file.
    fn summary(&mut self, ui: &mut Ui, state: &mut AppState) -> Option<Ask> {
        let t = tokens(ui.ctx());
        let mut ask = None;
        let Some(profile) = &state.profile else {
            return None;
        };
        let saved = state.profile_path.is_some();
        let name = if profile.name.trim().is_empty() {
            tr("profile.new_name").to_owned()
        } else {
            profile.name.clone()
        };
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(name)
                .font(font(Weight::Semibold, t.s.h1 - 1.0))
                .color(t.c.text),
        );
        let lines = summary(profile);
        let pattern = profile.settings.branding.computer_name_pattern.clone();
        let mut rows: Vec<(String, String)> = Vec::new();
        for first in FIRST {
            if let Some((label, value)) = lines.iter().find(|(label, _)| *label == tr(first)) {
                rows.push(((*label).to_owned(), value.clone()));
                if first == "Contest" {
                    rows.push((tr("profile.computer_name").to_owned(), pattern.clone()));
                }
            }
        }
        for (label, value) in &lines {
            if !FIRST.iter().any(|first| tr(first) == *label) {
                rows.push(((*label).to_owned(), value.clone()));
            }
        }
        let limit = if self.show_all_lines {
            rows.len()
        } else {
            SUMMARY.min(rows.len())
        };
        ui.spacing_mut().item_spacing.y = 4.0;
        for (label, value) in rows.iter().take(limit) {
            kit::separator_flush(ui);
            ui.horizontal_top(|ui| {
                ui.allocate_ui_with_layout(vec2(100.0, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(100.0);
                    widgets::hint(ui, label);
                });
                widgets::paragraph(ui, value, Weight::Semibold, t.s.rem, t.c.text, 1.25);
            });
        }
        let more = trf("profile.more", &[("count", &(rows.len() - limit))]);
        if rows.len() > limit && link(ui, &more).clicked() {
            self.show_all_lines = true;
        }
        ui.add_space(10.0);
        // A profile kept here and on the Hub can be replaced by the Hub's copy, edited there.
        let entries = merged(&self.local, self.hub_profiles.as_deref());
        let hub_copy = entries
            .into_iter()
            .find(|entry| is_open(state, entry) && entry.file.is_some() && entry.hub_id.is_some());
        if let Some(entry) = hub_copy
            && Btn::new(tr("profile.use_hub")).small().show(ui).clicked()
        {
            self.apply(ui.ctx(), state, entry, true, RowAction::UseHub);
        }
        ui.horizontal(|ui| {
            let edit = Btn::new(tr("common.edit"))
                .small()
                .enabled(saved || state.has_edits())
                .show(ui);
            if edit.clicked() {
                ask = Some(Ask::Edit);
            }
            if kit::icon_button(ui, Icon::External, tr("profile.open_file")).clicked()
                && let Some(path) = super::profile_files().pick_file()
            {
                if state.has_edits() || self.typed.has_wifi_password() {
                    self.pending_discard = Some(PendingDiscard::Open(path));
                } else {
                    self.open(state, path);
                }
            }
        });
        ask
    }

    /// "Unsaved changes will be lost": asked before another profile replaces the one being edited.
    fn discard_question(&mut self, ctx: &egui::Context, state: &mut AppState) -> Option<Ask> {
        let pending = self.pending_discard.clone()?;
        let choice = widgets::confirm(
            ctx,
            "discard",
            420.0,
            tr("profile.discard_title"),
            tr("profile.discard_text"),
            tr("profile.discard"),
        );
        match choice {
            Some(true) => {
                self.pending_discard = None;
                match pending {
                    PendingDiscard::New => {
                        self.create(state);
                        return Some(Ask::Edit);
                    }
                    PendingDiscard::Open(path) => self.open(state, path),
                    PendingDiscard::Edit(path) => {
                        self.open(state, path.clone());
                        return (state.profile_path.as_ref() == Some(&path)).then_some(Ask::Edit);
                    }
                }
            }
            Some(false) => self.pending_discard = None,
            None => {}
        }
        None
    }

    /// The editor: the tabs at the left, the form of the chosen tab at the right.
    pub fn show_editor(
        &mut self,
        ui: &mut Ui,
        state: &mut AppState,
        tab: &mut Tab,
        library: &mut Library,
    ) -> Option<Ask> {
        if self.hub.busy() {
            ui.disable();
        }
        self.follow(ui.ctx(), state);
        let mut ask = None;
        // The sub-steps, numbered; the foot has Back and Next. They wrap in a narrow window rather
        // than widen the page past its edge.
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (at, (candidate, label, _)) in TABS.into_iter().enumerate() {
                if step_chip(ui, at + 1, tr(label), *tab == candidate).clicked() {
                    *tab = candidate;
                }
            }
        });
        ui.spacing_mut().item_spacing.y = tokens(ui.ctx()).s.gap;
        self.tab_page(ui, state, *tab, library);
        if self.delete_question(ui.ctx(), state) {
            ask = Some(Ask::Leave);
        }
        ask
    }

    fn tab_page(&mut self, ui: &mut Ui, state: &mut AppState, tab: Tab, library: &mut Library) {
        let Some(profile) = &state.profile else {
            return;
        };
        let (problems, warnings) = checked(profile, state.pick.contest.window);
        widgets::messages(ui, &problems, &warnings);
        match tab {
            Tab::General => {
                let stored = self.stored_text(state);
                if let Some(profile) = &mut state.profile {
                    forms::general(ui, profile, Some(&stored));
                }
                self.desktop(ui, state);
            }
            Tab::Network => {
                if let Some(profile) = &mut state.profile {
                    forms::network(ui, &mut profile.settings, &mut self.typed);
                }
            }
            Tab::Bookmarks => {
                if let Some(profile) = &mut state.profile {
                    forms::bookmarks_page(ui, &mut profile.settings, &mut self.typed);
                }
            }
            Tab::Recording => {
                if let Some(profile) = &mut state.profile {
                    forms::recording_page(ui, &mut profile.settings);
                }
            }
            Tab::Devices => {
                if let Some(profile) = &mut state.profile {
                    forms::devices(ui, &mut profile.settings);
                }
            }
            Tab::Advanced => {
                if let Some(profile) = &mut state.profile {
                    forms::stick_identity(ui, &mut profile.settings);
                }
                self.files.show(ui, state, library);
                forms::team_and_site(ui, &mut state.pick);
                self.profile_actions(ui, state);
            }
        }
    }

    /// Where the open profile is kept, and the contests that start from it.
    fn stored_text(&self, state: &AppState) -> String {
        let entries = merged(&self.local, self.hub_profiles.as_deref());
        let Some(entry) = entries.into_iter().find(|entry| is_open(state, entry)) else {
            return tr("profile.not_saved").to_owned();
        };
        let mut text = kept_text(&entry).to_owned();
        if !entry.default_for.is_empty() {
            let contests = entry.default_for.join(", ");
            text = trf(
                "profile.kept_default_for",
                &[("kept", &text), ("contests", &contests)],
            );
        }
        text
    }

    /// Check profile, Save and the file actions, from the right edge in.
    pub fn editor_tools(&mut self, ui: &mut Ui, state: &mut AppState) {
        let has = state.profile.is_some();
        if Btn::new(tr("common.save"))
            .primary()
            .enabled(has && !self.typed.is_reading_wifi())
            .show(ui)
            .clicked()
        {
            self.pending_discard = None;
            self.save(ui.ctx(), state);
        }
        if Btn::new(tr("profile.check"))
            .enabled(has)
            .show(ui)
            .clicked()
        {
            self.clear_messages();
            let ready = state
                .profile
                .as_ref()
                .is_some_and(|p| checked(p, state.pick.contest.window).0.is_empty());
            if ready {
                tr("profile.ready").clone_into(&mut self.status);
            } else {
                tr("profile.needs_attention").clone_into(&mut self.failure);
            }
        }
        let outside = state
            .profile_path
            .as_ref()
            .zip(state.data())
            .is_some_and(|(path, data)| !path.starts_with(data));
        let items = [
            (Icon::Copy, tr("profile.save_copy"), outside),
            (Icon::External, tr("profile.save_as"), has),
            (Icon::Folder, tr("profile.open_file"), true),
        ];
        match kit::icon_group(ui, &items) {
            Some(0) => self.save_in_forge_folder(state),
            Some(1) => {
                if let Some(path) = super::profile_files()
                    .set_file_name("contest-profile.json")
                    .save_file()
                {
                    self.save_as(state, &path);
                }
            }
            Some(2) => {
                if let Some(path) = super::profile_files().pick_file() {
                    if state.has_edits() || self.typed.has_wifi_password() {
                        self.pending_discard = Some(PendingDiscard::Open(path));
                    } else {
                        self.open(state, path);
                    }
                }
            }
            _ => {}
        }
    }

    /// "Delete this profile?" for the one in the editor. True once it is gone.
    fn delete_question(&mut self, ctx: &egui::Context, state: &mut AppState) -> bool {
        self.force_question(ctx, state);
        if self.confirm_delete.is_none() {
            return false;
        }
        let choice = widgets::confirm(
            ctx,
            "delete-profile",
            420.0,
            tr("profile.delete_title"),
            tr("profile.delete_text"),
            tr("profile.delete"),
        );
        match choice {
            Some(true) => {
                let Some((file, id)) = self.confirm_delete.take() else {
                    return false;
                };
                let entries = merged(&self.local, self.hub_profiles.as_deref());
                let found = entries.into_iter().find(|entry| match &file {
                    Some(file) => entry.file.as_ref() == Some(file),
                    None => id.is_some() && entry.hub_id == id,
                });
                match found {
                    Some(entry) => {
                        let here = is_open(state, &entry);
                        self.apply(ctx, state, entry, here, RowAction::ConfirmDelete);
                        here
                    }
                    // Never saved: there is nothing to delete but the edits.
                    None if file.is_none() && id.is_none() => {
                        self.create(state);
                        true
                    }
                    None => false,
                }
            }
            Some(false) => {
                self.confirm_delete = None;
                false
            }
            None => false,
        }
    }

    /// The Hub kept the profile because contests start from it: names them and asks again.
    fn force_question(&mut self, ctx: &egui::Context, state: &AppState) {
        let Some(((file, id), contests)) = self.confirm_force.clone() else {
            return;
        };
        let names = contests.join(", ");
        let text = trn(
            "profile.in_use",
            contests.len() as u64,
            &[("contests", &names)],
        );
        match widgets::confirm(
            ctx,
            "delete-profile-force",
            420.0,
            tr("profile.force_title"),
            &text,
            tr("profile.force_delete"),
        ) {
            Some(true) => {
                self.confirm_force = None;
                let entries = merged(&self.local, self.hub_profiles.as_deref());
                let found = entries.into_iter().find(|entry| match &file {
                    Some(file) => entry.file.as_ref() == Some(file),
                    None => id.is_some() && entry.hub_id == id,
                });
                // Recheck: the question may have been asked in another account or organisation.
                let same = self.delete_scope.as_ref() == Some(&scope_of(state));
                if let (Some(entry), Some(id), true) = (found, id, same) {
                    self.deleting_active = is_open(state, &entry);
                    self.hub.delete(
                        ctx,
                        id,
                        entry.file,
                        state.data().map(std::path::Path::to_path_buf),
                        true,
                    );
                }
            }
            Some(false) => self.confirm_force = None,
            None => {}
        }
    }
}

/// A text link, as the design has for "+3 more".
fn link(ui: &mut Ui, text: &str) -> egui::Response {
    let t = tokens(ui.ctx());
    let galley =
        ui.painter()
            .layout_no_wrap(text.to_owned(), font(Weight::Semibold, t.s.rem), t.c.accent);
    let (rect, response) = ui.allocate_exact_size(galley.size() + vec2(8.0, 10.0), Sense::click());
    ui.painter()
        .galley(rect.left_top() + vec2(0.0, 5.0), galley, t.c.accent);
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// One tab of the editor, painted like a sidebar row.
/// One numbered sub-step of the editor.
fn step_chip(ui: &mut Ui, number: usize, label: &str, on: bool) -> egui::Response {
    let t = tokens(ui.ctx());
    let text = format!("{number}  {label}");
    let galley = ui.painter().layout_no_wrap(
        text,
        font(Weight::Semibold, t.s.rem),
        if on { t.c.selected_text } else { t.c.text },
    );
    let (rect, response) =
        ui.allocate_exact_size(vec2(galley.size().x + 24.0, 28.0), Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, on, label));
    if on {
        ui.painter().rect_filled(rect, t.s.radius, t.c.accent_soft);
    } else if response.hovered() {
        ui.painter().rect_filled(rect, t.s.radius, t.c.soft);
    }
    ui.painter().galley(
        egui::pos2(rect.left() + 12.0, rect.center().y - galley.size().y / 2.0),
        galley,
        t.c.text,
    );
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

#[cfg(test)]
mod tests {
    use egui_kittest::{
        Harness,
        kittest::{NodeT, Queryable},
    };

    use super::*;

    /// Moving a field between tabs must not drop it: each field is found on its tab, and nowhere
    /// else. The Wi-Fi password row only shows once a network is named.
    #[test]
    fn every_profile_field_is_on_the_tab_it_was_moved_to() {
        let tabs: [(Tab, &[&str]); 6] = [
            (
                Tab::General,
                &[
                    "Name",
                    "Computer name",
                    "Ask contestants for",
                    "Welcome text",
                ],
            ),
            (
                Tab::Network,
                &[
                    "Network name",
                    "Password",
                    "Let contestants add other networks",
                    "Site to add",
                    "Wait before opening (seconds)",
                ],
            ),
            (Tab::Bookmarks, &["Bookmark to add"]),
            (Tab::Recording, &["Screenshots"]),
            (
                Tab::Devices,
                &["Block Bluetooth", "Block contestant USB storage"],
            ),
            (
                Tab::Advanced,
                &["Display name", "USB label", "Team and site"],
            ),
        ];
        let data = tempfile::tempdir().expect("folder");
        for (tab, _) in &tabs {
            let mut state = AppState::load(Some(data.path().to_owned()));
            let profile = state.profile.as_mut().expect("profile");
            profile.settings.wifi = Some(ck_protocol::Wifi {
                ssid: "Venue".to_owned(),
                password: None,
                security: None,
                hidden: false,
            });
            profile.settings.fallback = Some(ck_protocol::FallbackPolicy {
                enabled: true,
                after_s: 120,
                resolvers: Vec::new(),
            });
            let screen = Screen {
                typed: forms::Typed::read(state.profile.as_ref().expect("profile")),
                ..Screen::default()
            };
            let mut library = Library::default();
            let tab = *tab;
            let mut harness = Harness::builder()
                .with_size([900.0, 3000.0])
                .with_accessibility_check(false)
                .build_ui_state(
                    |ui, (screen, state, library): &mut (Screen, AppState, Library)| {
                        crate::theme::apply(ui.ctx(), crate::theme::Look::default());
                        screen.tab_page(ui, state, tab, library);
                    },
                    (screen, state, std::mem::take(&mut library)),
                );
            harness.run_steps(4);
            for (other, others) in &tabs {
                for label in *others {
                    let found = harness.query_all_by_label(label).count() > 0;
                    assert_eq!(found, *other == tab, "{label} on {}", tab_name(tab));
                }
            }
        }
    }

    /// A thousand bookmarks, a full list of sites and a hundred files: the pages and the windows with
    /// every row stay quick, and the add buttons wait at the caps.
    #[test]
    fn huge_lists_stay_fast_and_the_caps_hold() {
        use eframe::egui::accesskit::Role;
        let data = tempfile::tempdir().expect("folder");
        for tab in [Tab::Bookmarks, Tab::Network, Tab::Advanced] {
            let mut state = AppState::load(Some(data.path().to_owned()));
            let profile = state.profile.as_mut().expect("profile");
            profile.settings.branding.bookmarks = (0..1000)
                .map(|n| ck_protocol::Bookmark {
                    title: format!("Mark {n}"),
                    url: format!("https://example{n}.org"),
                })
                .collect();
            profile.settings.network.allowed_domains = (0..ck_protocol::MAX_ALLOWED_SITES)
                .map(|n| format!(".site{n}.org"))
                .collect();
            profile.files = (0..100)
                .map(|n| ck_admin_core::ProfileFile {
                    name: format!("file{n}.pdf"),
                    target: ck_protocol::FileTarget::Desktop,
                })
                .collect();
            let mut screen = Screen {
                typed: forms::Typed::read(state.profile.as_ref().expect("profile")),
                ..Screen::default()
            };
            screen.typed.marks.add = "Rules https://example.org/rules".to_owned();
            screen.typed.sites.add = "example.org".to_owned();
            let mut harness = Harness::builder()
                .with_size([900.0, 3000.0])
                .with_accessibility_check(false)
                .build_ui_state(
                    |ui, (screen, state, library): &mut (Screen, AppState, Library)| {
                        crate::theme::apply(ui.ctx(), crate::theme::Look::default());
                        screen.tab_page(ui, state, tab, library);
                    },
                    (screen, state, Library::default()),
                );
            let started = std::time::Instant::now();
            harness.run_steps(3);
            harness.get_by_label("View all\u{2026}").click();
            harness.run_steps(3);
            assert!(started.elapsed().as_secs() < 20, "{}", tab_name(tab));
            let add = match tab {
                Tab::Bookmarks => "Add bookmark",
                Tab::Network => "Add site",
                _ => "Add file\u{2026}",
            };
            let buttons: Vec<_> = harness
                .query_all_by_role_and_label(Role::Button, add)
                .collect();
            assert!(!buttons.is_empty());
            for button in buttons {
                assert!(button.accesskit_node().is_disabled(), "{add} at the cap");
            }
            {
                let profile = harness.state_mut().1.profile.as_mut().expect("profile");
                match tab {
                    Tab::Bookmarks => profile
                        .settings
                        .branding
                        .bookmarks
                        .truncate(forms::MAX_BOOKMARKS - 1),
                    // The sites the stick gets on top of the typed ones count against the cap too.
                    Tab::Network => {
                        profile.settings.branding.bookmarks.truncate(3);
                        let added = ck_admin_core::added_sites(&profile.settings).len();
                        profile
                            .settings
                            .network
                            .allowed_domains
                            .truncate(ck_protocol::MAX_ALLOWED_SITES - 1 - added);
                    }
                    _ => profile.files.truncate(ck_protocol::MAX_STICK_FILES - 1),
                }
            }
            harness.run_steps(3);
            let buttons: Vec<_> = harness
                .query_all_by_role_and_label(Role::Button, add)
                .collect();
            assert!(!buttons.is_empty());
            for button in buttons {
                assert!(
                    !button.accesskit_node().is_disabled(),
                    "{add} below the cap"
                );
            }
        }
    }

    fn tab_name(tab: Tab) -> &'static str {
        TABS.iter().find(|t| t.0 == tab).map_or("?", |t| t.1)
    }
}
