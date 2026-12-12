//! The profile editor: the settings every stick of a contest gets. It shows what `ck-admin-core`
//! says is wrong with the profile, as `ContestPage.svelte` of the earlier web window does.

use std::path::{Path, PathBuf};

use ck_admin_core::{
    HUB_URL, HubNotice, Profile, ProfileSummary, add_wallpaper, copy_files, folder_of,
};
use eframe::egui::{self, Ui};

use crate::contest::forms::{self, Typed};
use crate::contest::hub_profiles::{Outcome, Panel};
use crate::contest::preview::{self, Asked, Picture};
use crate::folder::Local;
use crate::state::AppState;
use crate::theme::tokens;
use crate::widgets::{self, Btn, Tone};

const PICTURES: [&str; 5] = ["png", "jpg", "jpeg", "webp", "bmp"];

#[derive(Clone, PartialEq, Eq)]
enum PendingDiscard {
    New,
    Open(PathBuf),
}

type DeleteTarget = (Option<PathBuf>, Option<String>);

#[derive(Default)]
pub struct Screen {
    /// The profile that the typed texts were last read from.
    revision: Option<u64>,
    typed: Typed,
    picture: Picture,
    files: super::files::Files,
    hub: Panel,
    /// The profiles on the Hub, listed when the admin signs in and after every save.
    /// None until the Hub has answered, so a failed request is not read as an empty list.
    pub(super) hub_profiles: Option<Vec<ProfileSummary>>,
    /// The contests of the organization on the Hub, to choose from; none while signed out.
    pub(super) hub_contests: Option<Vec<ck_admin_core::HubContest>>,
    /// The notice the organization saved on the Hub; none while signed out or when none is saved.
    hub_privacy_notice: Option<HubNotice>,
    /// The profiles in the Forge folder, read again when the open profile or its file changes.
    local: Vec<Local>,
    local_key: Option<(u64, Option<PathBuf>, bool)>,
    /// The account the Hub's list was asked for.
    listed_for: Option<String>,
    /// Confirmation state before replacing unsaved edits or deleting a saved profile.
    pending_discard: Option<PendingDiscard>,
    confirm_delete: Option<DeleteTarget>,
    deleting_active: bool,
    /// What the last action did, and why one failed.
    status: String,
    failure: String,
    wallpaper_failure: String,
    /// What is typed in the search box over the saved profiles, and how many rows are shown.
    search: String,
    rows_shown: usize,
    /// Whether the pop-up with every saved profile is open, and its filter on where they are kept.
    viewing_all: bool,
    kept: Kept,
    /// The profile whose details are open in the pop-up.
    preview: Option<Preview>,
}

/// Rows of saved profiles shown at first, and added by each "Show more".
const PAGE: usize = 8;

/// Which saved profiles the pop-up lists, by where they are kept.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Kept {
    #[default]
    Any,
    Computer,
    Hub,
    Both,
    ComputerOnly,
    HubOnly,
}

impl Kept {
    fn allows(self, entry: &Entry) -> bool {
        let (here, hub) = (entry.file.is_some(), entry.hub_id.is_some());
        match self {
            Self::Any => true,
            Self::Computer => here,
            Self::Hub => hub,
            Self::Both => here && hub,
            Self::ComputerOnly => here && !hub,
            Self::HubOnly => !here && hub,
        }
    }
}

/// A saved profile's settings in words, for the pop-up.
struct Preview {
    entry: Entry,
    lines: Vec<(&'static str, String)>,
}

/// What is wrong with a profile and what is odd about it.
fn checked(profile: &Profile) -> (Vec<String>, Vec<String>) {
    let mut profile = profile.clone();
    // The server address is not set in the window: a stick gets it when the admin is signed in.
    HUB_URL.clone_into(&mut profile.settings.api.url);
    let mut problems: Vec<String> = profile.problems().iter().map(ToString::to_string).collect();
    if let Err(error) = profile.credential_scope() {
        problems.push(error.to_string());
    }
    (problems, profile.warnings())
}

/// `add_wallpaper`, but a picture that is already in place is not copied onto itself: it may be
/// the chosen file under another name (a link), which copying would empty.
fn copy_wallpaper(profile: &Path, source: &Path) -> Result<String, String> {
    let there = source
        .extension()
        .and_then(|extension| extension.to_str())
        .map(|extension| {
            let name = format!("wallpaper.{}", extension.to_ascii_lowercase());
            folder_of(profile).join(name)
        })
        .filter(|there| same_picture(there, source));
    add_wallpaper(profile, there.as_deref().unwrap_or(source)).map_err(|e| e.to_string())
}

fn same_picture(first: &Path, second: &Path) -> bool {
    let size = |path| std::fs::metadata(path).map(|meta| meta.len()).ok();
    // The sizes first, so that a huge file is not read to compare it.
    size(first).is_some()
        && size(first) == size(second)
        && std::fs::read(first).ok() == std::fs::read(second).ok()
}

/// Whether a wallpaper other than `source` lies in `folder`, where copying `source` would replace
/// or remove it.
fn holds_another_wallpaper(folder: &Path, source: &Path) -> bool {
    let ours = std::fs::read(source).ok();
    PICTURES.iter().any(|extension| {
        std::fs::read(folder.join(format!("wallpaper.{extension}")))
            .is_ok_and(|there| Some(there) != ours)
    })
}

/// A saved profile, once, with the places it is kept.
#[derive(Debug, PartialEq, Eq)]
struct Entry {
    name: String,
    /// Its file on this computer.
    file: Option<PathBuf>,
    /// The id the Hub knows it by.
    hub_id: Option<String>,
    /// The contests the Hub starts from this profile.
    default_for: Vec<String>,
}

/// One entry for each profile: the ones saved here and on the Hub are the same profile when the Hub
/// id matches, and the rest are kept in one place only. By name.
fn merged(local: &[Local], hub: Option<&[ProfileSummary]>) -> Vec<Entry> {
    let known = hub.unwrap_or_default();
    let mut entries: Vec<Entry> = local
        .iter()
        .map(|item| Entry {
            name: item.name.clone(),
            file: Some(item.path.clone()),
            hub_id: item
                .hub_id
                .clone()
                // Without the Hub's answer an id cannot be told wrong, so it stays.
                .filter(|id| hub.is_none() || known.iter().any(|on_hub| &on_hub.id == id)),
            default_for: Vec::new(),
        })
        .collect();
    for summary in known {
        if !entries
            .iter()
            .any(|entry| entry.hub_id.as_ref() == Some(&summary.id))
        {
            entries.push(Entry {
                name: summary.name.clone(),
                file: None,
                hub_id: Some(summary.id.clone()),
                default_for: Vec::new(),
            });
        }
    }
    for entry in &mut entries {
        if let Some(on_hub) = known.iter().find(|s| Some(&s.id) == entry.hub_id.as_ref()) {
            entry.default_for.clone_from(&on_hub.default_for);
        }
    }
    entries.sort_by_key(|entry| entry.name.to_lowercase());
    entries
}

/// Whether `entry` is the profile in the editor.
fn is_open(state: &AppState, entry: &Entry) -> bool {
    match &entry.file {
        Some(file) => state.profile_path.as_ref() == Some(file),
        // Without an id both sides would be `None` and match.
        None => {
            entry.hub_id.is_some()
                && state.profile.as_ref().and_then(|p| p.hub_id.as_ref()) == entry.hub_id.as_ref()
        }
    }
}

/// The settings of a profile that matter when choosing one, in words.
fn summary(profile: &Profile) -> Vec<(&'static str, String)> {
    let s = &profile.settings;
    let or_dash = |text: &str| {
        if text.trim().is_empty() {
            "\u{2014}".to_owned()
        } else {
            text.trim().to_owned()
        }
    };
    let yes = |on: bool| if on { "Blocked" } else { "Allowed" }.to_owned();
    let bookmarks: Vec<&str> = s
        .branding
        .bookmarks
        .iter()
        .map(|b| b.title.as_str())
        .collect();
    vec![
        ("Contest", or_dash(&s.contest.name)),
        (
            "Platform",
            format!("{:?}", s.contest.platform).replace("Vjudge", "VJudge"),
        ),
        ("Contest ID", or_dash(&s.contest.contest_id)),
        (
            "Ends",
            s.contest
                .end
                .map_or_else(|| "Not set".to_owned(), |end| end.to_string()),
        ),
        (
            "Team",
            if s.team.trim().is_empty() {
                "Left to the stick".to_owned()
            } else {
                s.team.trim().to_owned()
            },
        ),
        ("Site", or_dash(&s.site)),
        (
            "Wi-Fi",
            s.wifi
                .as_ref()
                .map_or_else(|| "none".to_owned(), |w| w.ssid.clone()),
        ),
        ("Other Wi-Fi networks", yes(!s.allow_other_wifi)),
        ("Screen recording", format!("{:?}", s.recording.mode)),
        ("Allowed sites", s.network.allowed_domains.len().to_string()),
        ("Bookmarks", or_dash(&bookmarks.join(", "))),
        (
            "Contestant sign-in",
            match s.identity_required {
                ck_protocol::IdentityRequired::Name => "Name",
                ck_protocol::IdentityRequired::Team => "Team name",
                _ => "Not asked",
            }
            .to_owned(),
        ),
        ("Bluetooth", yes(s.block_bluetooth)),
        ("Other USB storage", yes(s.block_usb_storage)),
        (
            "Stick key",
            profile.stick_key_window.as_ref().map_or_else(
                || "No expiry (valid until you retire it)".to_owned(),
                |w| format!("{} to {}", w.valid_from, w.valid_until),
            ),
        ),
    ]
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowAction {
    Preview,
    Open,
    /// Replaces the local copy with the Hub's version (a profile edited in the Hub).
    UseHub,
    AskDelete,
    ConfirmDelete,
    CancelDelete,
}

/// A saved profile as one row: its name, where it is kept and the actions for it.
fn profile_row(ui: &mut Ui, entry: &Entry, open: bool, confirming: bool) -> Option<RowAction> {
    let kept = match (&entry.file, &entry.hub_id) {
        (Some(_), Some(_)) => "On this computer & Hub",
        (Some(_), None) => "On this computer only",
        (None, _) => "On the Hub only",
    };
    let mut action = None;
    let default_for = format!("Default for {}", entry.default_for.join(", "));
    let tags: &[&str] = if entry.default_for.is_empty() {
        &[kept]
    } else {
        &[kept, &default_for]
    };
    widgets::path_row(ui, &entry.name, tags, |ui| {
        if confirming {
            if Btn::new("Delete").danger().small().show(ui).clicked() {
                action = Some(RowAction::ConfirmDelete);
            }
            if Btn::new("Cancel").small().show(ui).clicked() {
                action = Some(RowAction::CancelDelete);
            }
            return;
        }
        if open {
            widgets::pill(ui, Tone::Ok, "Open now");
        } else {
            let label = if entry.file.is_some() {
                "Open"
            } else {
                "Download"
            };
            if Btn::new(label).small().show(ui).clicked() {
                action = Some(RowAction::Open);
            }
        }
        if entry.file.is_some()
            && entry.hub_id.is_some()
            && Btn::new("Use Hub version").small().show(ui).clicked()
        {
            action = Some(RowAction::UseHub);
        }
        if Btn::new("Preview").small().show(ui).clicked() {
            action = Some(RowAction::Preview);
        }
        if Btn::new("Delete\u{2026}").small().show(ui).clicked() {
            action = Some(RowAction::AskDelete);
        }
    });
    action
}

fn profile_files() -> rfd::FileDialog {
    rfd::FileDialog::new().add_filter("Contest profile", &["json"])
}

/// Puts the Hub's notice into the profile's. Only a notice the Hub saved is ever written, never a
/// default. Nothing applies unless the Hub's answer belongs to the account signed in now, so another
/// organization's notice is never copied; an older Hub (`Unknown`) never wipes a notice, and a Hub
/// with none saved clears it.
fn apply_notice(
    listed_for: Option<&str>,
    signed_in: Option<&str>,
    notice: &HubNotice,
    current: &mut Option<String>,
) {
    if listed_for != signed_in {
        return;
    }
    let wanted = match notice {
        HubNotice::Unknown => return,
        HubNotice::NoneSaved => None,
        HubNotice::Saved(text) => Some(text.clone()),
    };
    if *current != wanted {
        *current = wanted;
    }
}

impl Screen {
    /// Called every frame, whatever page is shown: takes what the Hub answered, follows the shared
    /// state and says whether the profile may be saved now.
    pub fn poll(&mut self, ctx: &egui::Context, state: &mut AppState) {
        if let Some(outcome) = self.hub.receive() {
            self.take(ctx, outcome, state);
        }
        self.follow(ctx, state);
        if let (Some(notice), Some(profile)) = (&self.hub_privacy_notice, &mut state.profile) {
            apply_notice(
                self.listed_for.as_deref(),
                state.hub_email.as_deref(),
                notice,
                &mut profile.settings.privacy_notice,
            );
        }
        if self.listed_for != state.hub_email && !self.hub.busy() {
            self.listed_for.clone_from(&state.hub_email);
            self.hub_profiles = None;
            self.hub_contests = None;
            self.hub_privacy_notice = None;
            if state.hub_email.is_some() {
                self.hub.list(ctx);
            }
        }
        // A save now would write the file a Hub request is writing.
        state.blocked = self
            .hub
            .busy()
            .then(|| "Please wait until the Hub request has finished.".to_owned());
    }

    fn take(&mut self, ctx: &egui::Context, outcome: Outcome, state: &mut AppState) {
        match outcome {
            Outcome::Listed(profiles) => {
                self.hub_profiles = Some(profiles);
                // The Hub answers: an earlier "sign in again" or 503 is no longer true.
                self.failure.clear();
                // The contests come next, for the contest field.
                self.hub.contests(ctx);
            }
            Outcome::Contests(contests) => {
                self.hub_contests = Some(contests);
                self.hub.privacy_notice(ctx);
            }
            Outcome::PrivacyNotice(Ok(notice)) => self.hub_privacy_notice = Some(notice),
            // Plain and not written: the profile keeps what it had.
            Outcome::PrivacyNotice(Err(why)) => self.failure = why,
            Outcome::Previewed(id, profile) => {
                // The pop-up may be closed, or show another profile by now.
                if let Some(preview) = &mut self.preview
                    && preview.entry.hub_id.as_ref() == Some(&id)
                {
                    preview.lines = summary(&profile);
                }
            }
            Outcome::Loaded(loaded) => {
                self.status = format!("Loaded {} from the Hub", loaded.profile.name);
                state.use_profile(loaded.profile, Some(loaded.path));
            }
            Outcome::Saved(profile, path) => {
                self.status = format!("Saved {} here and on the Hub", profile.name);
                // The Hub has the password now; until then a failed save keeps it for the next try.
                self.typed.forget_wifi_password();
                state.use_profile(*profile, Some(path));
                // The Hub's list now has this profile.
                self.hub.list(ctx);
            }
            Outcome::Deleted => {
                "Deleted profile.".clone_into(&mut self.status);
                if self.deleting_active {
                    self.deleting_active = false;
                    state.use_profile(Profile::template(), None);
                }
                self.refresh_local(state);
                if state.hub_email.is_some() {
                    self.hub.list(ctx);
                }
            }
            Outcome::Failed(why) => {
                self.deleting_active = false;
                if let Some(preview) = &mut self.preview
                    && preview.entry.file.is_none()
                {
                    preview.lines = vec![("Problem", why.clone())];
                }
                self.failure = why;
            }
        }
    }

    /// Reads the typed texts again when another profile is being edited, and the wallpaper when it
    /// changed.
    fn follow(&mut self, ctx: &egui::Context, state: &AppState) {
        if self.revision != Some(state.profile_revision) {
            self.revision = Some(state.profile_revision);
            self.typed = state.profile.as_ref().map_or_default(Typed::read);
            self.wallpaper_failure.clear();
        }
        // A save changes `is_unsaved` even when the file and the profile stay the same ones.
        let key = (
            state.profile_revision,
            state.profile_path.clone(),
            state.is_unsaved(),
        );
        if self.local_key.as_ref() != Some(&key) {
            self.local_key = Some(key);
            self.refresh_local(state);
        }
        self.picture.follow(ctx, state);
    }

    fn refresh_local(&mut self, state: &AppState) {
        self.local = state.data().map_or_default(crate::folder::list_local);
    }

    /// The page "Contest profile".
    pub fn show(&mut self, ui: &mut Ui, state: &mut AppState) {
        // A request to the Hub is running: nothing here can change until it has ended.
        if self.hub.busy() {
            ui.disable();
        }
        self.profiles_card(ui, state);
        // An action above may have taken another profile in.
        self.follow(ui.ctx(), state);
        let Some(profile) = &mut state.profile else {
            widgets::card(ui, |ui| {
                widgets::text(ui, "Start with a new profile, or open one you saved.");
            });
            return;
        };
        let (problems, warnings) = checked(profile);
        widgets::messages(ui, &problems, &warnings);
        let ready = problems.is_empty();
        widgets::card(ui, |ui| {
            if let Some(profile) = &mut state.profile {
                forms::contest(
                    ui,
                    profile,
                    state.profile_revision,
                    self.hub_contests.as_deref(),
                    // Signed in and the Hub is answering: the list is on its way.
                    state.hub_email.is_some() && self.hub_contests.is_none() && self.hub.busy(),
                );
            }
            self.contest_buttons(ui, state, ready);
        });
        if let Some(profile) = &mut state.profile {
            forms::identity_card(ui, &mut profile.settings);
        }
        self.other_places(ui, state);
    }

    /// The page "Branding".
    pub fn show_branding(&mut self, ui: &mut Ui, state: &mut AppState) {
        if self.hub.busy() {
            ui.disable();
        }
        self.follow(ui.ctx(), state);
        if state.profile.is_some() {
            widgets::card(ui, |ui| self.desktop(ui, state));
            widgets::card(ui, |ui| self.files.show(ui, state));
        }
    }

    /// The page "Connectivity".
    pub fn show_connectivity(&mut self, ui: &mut Ui, state: &mut AppState) {
        if self.hub.busy() {
            ui.disable();
        }
        self.follow(ui.ctx(), state);
        if let Some(profile) = &mut state.profile {
            forms::connectivity(ui, &mut profile.settings, &mut self.typed);
        }
    }

    /// The page "Screen recording".
    pub fn show_recording(&mut self, ui: &mut Ui, state: &mut AppState) {
        if self.hub.busy() {
            ui.disable();
        }
        if let Some(profile) = &mut state.profile {
            forms::recording_page(ui, &mut profile.settings);
        }
    }

    /// The result and the failure of the last save or Hub request, for the notice strip.
    pub fn notices(&self) -> Vec<(Tone, &str)> {
        vec![(Tone::Error, &self.failure), (Tone::Ok, &self.status)]
    }

    /// Start over with an empty profile, asking first when there are edits to lose.
    fn new_profile(&mut self, state: &mut AppState) {
        if state.is_unsaved() || self.typed.has_wifi_password() {
            self.pending_discard = Some(PendingDiscard::New);
        } else {
            self.create(state);
        }
    }

    /// Under the contest fields, as in the design: Open, Save and Check profile.
    fn contest_buttons(&mut self, ui: &mut Ui, state: &mut AppState, ready: bool) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if Btn::new("Open\u{2026}").show(ui).clicked()
                && let Some(path) = profile_files().pick_file()
            {
                if state.is_unsaved() || self.typed.has_wifi_password() {
                    self.pending_discard = Some(PendingDiscard::Open(path));
                } else {
                    self.open(state, path);
                }
            }
            let has = state.profile.is_some();
            if Btn::new("Save")
                .enabled(has && !self.typed.is_reading_wifi())
                .show(ui)
                .clicked()
            {
                self.pending_discard = None;
                self.save(ui.ctx(), state);
            }
            if Btn::new("Check profile").enabled(has).show(ui).clicked() {
                self.clear_messages();
                if ready {
                    "The profile is complete and ready to be written.".clone_into(&mut self.status);
                } else {
                    "The profile needs attention. Please review the problems listed on this page."
                        .clone_into(&mut self.failure);
                }
            }
        });
        if let Some(pending) = self.pending_discard.clone() {
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = tokens(ui.ctx()).s.gap;
                widgets::hint(ui, "Unsaved changes will be lost.");
                if Btn::new("Discard").danger().small().show(ui).clicked() {
                    self.pending_discard = None;
                    match pending {
                        PendingDiscard::New => self.create(state),
                        PendingDiscard::Open(path) => self.open(state, path),
                    }
                }
                if Btn::new("Cancel").small().show(ui).clicked() {
                    self.pending_discard = None;
                }
            });
        }
    }

    /// The saved profiles, from this computer and, when signed in, from the Hub, one row each.
    /// Reads the saved profile for the pop-up. One that is only on the Hub is asked for, and not
    /// downloaded for a look: Open downloads it.
    fn open_preview(&mut self, ctx: &egui::Context, entry: Entry) {
        let lines = match entry.file.as_deref().map(Profile::load) {
            Some(Ok(profile)) => summary(&profile),
            Some(Err(error)) => vec![("Problem", error.to_string())],
            // No lines yet: the pop-up shows a skeleton until the Hub answers or fails.
            None => match &entry.hub_id {
                Some(id) => {
                    self.hub.peek(ctx, id.clone());
                    Vec::new()
                }
                None => vec![("Problem", "This profile has no file.".to_owned())],
            },
        };
        self.preview = Some(Preview { entry, lines });
    }

    fn preview_dialog(&mut self, ctx: &egui::Context, state: &mut AppState) {
        let busy = self.hub.busy();
        let Some(preview) = &self.preview else {
            return;
        };
        let (open, dismissed) = widgets::dialog(ctx, "profile-preview", 520.0, |ui| {
            let close = widgets::dialog_title(ui, &preview.entry.name);
            if preview.lines.is_empty() {
                widgets::skeleton(ui, &[(0.7, 14.0), (0.9, 14.0), (0.5, 14.0), (0.8, 14.0)]);
            }
            for (label, value) in &preview.lines {
                ui.horizontal_top(|ui| {
                    ui.add_sized([150.0, 0.0], egui::Label::new(*label));
                    widgets::text(ui, value);
                });
            }
            // Not while the Hub is still answering: a second request would overlap the first.
            let open = ui
                .add_enabled_ui(!busy, |ui| Btn::new("Open").primary().show(ui).clicked())
                .inner;
            (open, close)
        });
        let (open, close) = open;
        if !(open || close || dismissed) {
            return;
        }
        let Some(preview) = self.preview.take() else {
            return;
        };
        if open {
            self.confirm_delete = None;
            match (preview.entry.file, preview.entry.hub_id) {
                (Some(path), _) => self.open(state, path),
                (None, Some(id)) => {
                    self.clear_messages();
                    match state.data() {
                        Some(data) => self.hub.load(ctx, id, data.join("profiles")),
                        None => {
                            "The Forge folder could not be found.".clone_into(&mut self.failure);
                        }
                    }
                }
                (None, None) => {}
            }
        }
    }

    /// One saved-profile row. Says the row's place in `entries`, whether it is the open profile, and
    /// the button pressed.
    fn row(
        &self,
        ui: &mut Ui,
        state: &AppState,
        entries: &[Entry],
        at: usize,
    ) -> Option<(usize, bool, RowAction)> {
        let entry = &entries[at];
        let here = is_open(state, entry);
        let key = (entry.file.clone(), entry.hub_id.clone());
        let confirming = self.confirm_delete.as_ref() == Some(&key);
        let action = ui
            .push_id(("saved", at), |ui| profile_row(ui, entry, here, confirming))
            .inner;
        action.map(|action| (at, here, action))
    }

    /// The pop-up with every saved profile: a search box, a filter on where it is kept, and the rows.
    fn all_profiles(
        &mut self,
        ctx: &egui::Context,
        state: &AppState,
        entries: &[Entry],
    ) -> Option<(usize, bool, RowAction)> {
        let mut picked = None;
        let busy = self.hub.busy();
        let (close, dismissed) = widgets::dialog(ctx, "all-profiles", 640.0, |ui| {
            let close = widgets::dialog_title(ui, &format!("Saved profiles ({})", entries.len()));
            let before = (self.search.clone(), self.kept);
            widgets::Input::new(&mut self.search)
                .placeholder("Search profiles by name")
                .show(ui);
            widgets::select(
                ui,
                "kept-filter",
                &mut self.kept,
                &[
                    (Kept::Any, "Kept anywhere"),
                    (Kept::Computer, "On this computer"),
                    (Kept::Hub, "On the Hub"),
                    (Kept::Both, "On this computer & Hub"),
                    (Kept::ComputerOnly, "On this computer only"),
                    (Kept::HubOnly, "On the Hub only"),
                ],
            );
            if before != (self.search.clone(), self.kept) {
                self.rows_shown = PAGE;
            }
            let needle = self.search.trim().to_lowercase();
            let matching: Vec<usize> = (0..entries.len())
                .filter(|&at| {
                    self.kept.allows(&entries[at])
                        && (needle.is_empty() || entries[at].name.to_lowercase().contains(&needle))
                })
                .collect();
            let limit = self.rows_shown.max(PAGE);
            egui::ScrollArea::vertical()
                .id_salt("all-profiles")
                .max_height(ctx.content_rect().height() * 0.55)
                .show(ui, |ui| {
                    // A Hub request runs: a second one would overlap it, as on the page itself.
                    if busy {
                        ui.disable();
                    }
                    for &at in matching.iter().take(limit) {
                        if let Some(row) = self.row(ui, state, entries, at) {
                            picked = Some(row);
                        }
                    }
                    if matching.is_empty() {
                        widgets::hint(ui, "No matching profiles were found.");
                    }
                });
            if matching.len() > limit {
                widgets::hint(ui, &format!("Showing {limit} of {}.", matching.len()));
                if Btn::new(&format!("Show {} more", PAGE.min(matching.len() - limit)))
                    .small()
                    .show(ui)
                    .clicked()
                {
                    self.rows_shown = limit + PAGE;
                }
            }
            close
        });
        if close || dismissed {
            self.viewing_all = false;
        }
        picked
    }

    /// The card of saved profiles: always on the page, with the open profile and "See all".
    fn profiles_list(
        &mut self,
        ui: &mut Ui,
        state: &mut AppState,
        entries: &[Entry],
    ) -> Option<(usize, bool, RowAction)> {
        let mut picked = None;
        widgets::card(ui, |ui| {
            let title = if entries.is_empty() {
                "Profiles".to_owned()
            } else {
                format!("Profiles ({})", entries.len())
            };
            ui.horizontal(|ui| {
                widgets::title(ui, &title);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if Btn::new("New profile").small().show(ui).clicked() {
                        self.new_profile(state);
                    }
                    if state.hub_email.is_some() && Btn::new("Refresh").small().show(ui).clicked() {
                        self.clear_messages();
                        self.hub.list(ui.ctx());
                    }
                });
            });
            if entries.is_empty()
                && state.hub_email.is_some()
                && self.hub_profiles.is_none()
                && self.hub.busy()
            {
                widgets::skeleton(ui, &[(1.0, 36.0)]);
            } else if entries.is_empty() {
                let text = if state.hub_email.is_some() {
                    "There are no saved profiles yet. Save this one and it will be listed here."
                } else {
                    "There are no saved profiles yet. Sign in to see those on the Hub; you can still create and save profiles on this computer."
                };
                widgets::hint(ui, text);
            }
            if let Some(at) = entries.iter().position(|entry| is_open(state, entry))
                && let Some(row) = self.row(ui, state, entries, at)
            {
                picked = Some(row);
            }
            if !entries.is_empty()
                && Btn::new(&format!("See all ({})\u{2026}", entries.len()))
                    .small()
                    .show(ui)
                    .clicked()
            {
                self.viewing_all = true;
            }
        });
        picked
    }

    fn profiles_card(&mut self, ui: &mut Ui, state: &mut AppState) {
        let entries = merged(&self.local, self.hub_profiles.as_deref());
        if entries.is_empty() {
            self.confirm_delete = None;
            self.viewing_all = false;
        }
        let mut picked = self.profiles_list(ui, state, &entries);
        if self.viewing_all
            && let Some(row) = self.all_profiles(ui.ctx(), state, &entries)
        {
            picked = Some(row);
        }
        self.preview_dialog(ui.ctx(), state);
        let Some((at, here, action)) = picked else {
            return;
        };
        let Some(entry) = entries.into_iter().nth(at) else {
            return;
        };
        let key = (entry.file.clone(), entry.hub_id.clone());
        match action {
            RowAction::Preview => self.open_preview(ui.ctx(), entry),
            RowAction::AskDelete => self.confirm_delete = Some(key),
            RowAction::CancelDelete => self.confirm_delete = None,
            RowAction::ConfirmDelete => {
                self.confirm_delete = None;
                self.clear_messages();
                if let (Some(id), true) = (entry.hub_id, state.hub_email.is_some()) {
                    self.deleting_active = here;
                    self.hub.delete(
                        ui.ctx(),
                        id,
                        entry.file,
                        state.data().map(Path::to_path_buf),
                    );
                } else if let Some(path) = entry.file {
                    match crate::folder::delete_local(state.data(), &path) {
                        Ok(()) => {
                            "Deleted profile.".clone_into(&mut self.status);
                            if here {
                                state.use_profile(Profile::template(), None);
                            }
                            self.refresh_local(state);
                        }
                        Err(why) => self.failure = why,
                    }
                }
            }
            RowAction::UseHub => {
                self.confirm_delete = None;
                self.clear_messages();
                let target = state
                    .data()
                    .zip(entry.hub_id.as_ref())
                    .map(|(data, id)| data.join("profiles").join(id));
                match (entry.hub_id, state.data(), entry.file) {
                    // The download replaces the profile being edited: the discard rule of Open applies.
                    _ if here && state.is_unsaved() => {
                        "Please save your changes first; otherwise the Hub version would replace them."
                            .clone_into(&mut self.failure);
                    }
                    // The download goes to the Hub id's own folder; any other file would stay as a stale copy.
                    (Some(_), Some(_), Some(file))
                        if target.as_deref() != Some(folder_of(&file)) =>
                    {
                        "The file of this profile is outside the Forge folder. Please delete it or open the copy that is only on the Hub."
                            .clone_into(&mut self.failure);
                    }
                    (Some(id), Some(data), _) => self.hub.load(ui.ctx(), id, data.join("profiles")),
                    _ => "The Forge folder could not be found.".clone_into(&mut self.failure),
                }
            }
            RowAction::Open => {
                self.confirm_delete = None;
                match (entry.file, entry.hub_id) {
                    (Some(path), _) => self.open(state, path),
                    (None, Some(id)) => {
                        self.clear_messages();
                        match state.data() {
                            Some(data) => self.hub.load(ui.ctx(), id, data.join("profiles")),
                            None => {
                                "The Forge folder could not be found."
                                    .clone_into(&mut self.failure);
                            }
                        }
                    }
                    (None, None) => {}
                }
            }
        }
    }

    /// The card with the wallpaper, the welcome text and the bookmarks.
    fn desktop(&mut self, ui: &mut Ui, state: &mut AppState) {
        ui.spacing_mut().item_spacing.y = tokens(ui.ctx()).s.gap;
        widgets::title(ui, "Desktop");
        let Some(profile) = &mut state.profile else {
            return;
        };
        let name = profile.settings.branding.wallpaper.as_deref();
        match preview::picker(ui, &self.picture, name, &self.wallpaper_failure) {
            Some(Asked::Remove) => profile.settings.branding.wallpaper = None,
            Some(Asked::Choose) => {
                self.wallpaper_failure.clear();
                let picked = rfd::FileDialog::new()
                    .add_filter("Picture", &PICTURES)
                    .pick_file();
                if let Some(source) = picked {
                    self.use_wallpaper(ui.ctx(), state, &source);
                }
            }
            None => {}
        }
        if let Some(profile) = &mut state.profile {
            forms::welcome_and_bookmarks(ui, &mut profile.settings);
        }
    }

    /// Saving a profile that has a file to somewhere else. The earlier web window had neither
    /// button, so they stand apart at the end of the page.
    fn other_places(&mut self, ui: &mut Ui, state: &mut AppState) {
        let Some(path) = &state.profile_path else {
            return;
        };
        let outside = state.data().is_some_and(|data| !path.starts_with(data));
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = tokens(ui.ctx()).s.gap;
            if Btn::new("Save as\u{2026}").small().show(ui).clicked()
                && let Some(path) = profile_files()
                    .set_file_name("contest-profile.json")
                    .save_file()
            {
                self.save_as(state, &path);
            }
            let copy = "Save a copy in the Forge folder";
            if outside && Btn::new(copy).small().show(ui).clicked() {
                self.save_in_forge_folder(state);
            }
        });
    }

    /// Drops the last result and failure; a page left behind must not keep its notices.
    pub fn clear_messages(&mut self) {
        self.status.clear();
        self.failure.clear();
    }

    fn create(&mut self, state: &mut AppState) {
        self.clear_messages();
        state.use_profile(Profile::template(), None);
        "This is a new profile. Save it to build sticks.".clone_into(&mut self.status);
    }

    fn open(&mut self, state: &mut AppState, path: PathBuf) {
        self.clear_messages();
        match Profile::load(&path) {
            Ok(profile) => {
                self.status = format!("Opened {}", path.display());
                if profile.hub_id.is_some() {
                    // Saving sends this copy to the Hub, over any edit made there since.
                    self.status.push_str(
                        ". If you edited it on the Hub, please select \"Use Hub version\" first.",
                    );
                }
                state.use_profile(profile, Some(path));
            }
            Err(error) => self.failure = error.message(),
        }
    }

    /// Saves the file, and when signed in the Hub's copy too, so the two never differ.
    pub fn save(&mut self, ctx: &egui::Context, state: &mut AppState) {
        self.clear_messages();
        match state.save_profile() {
            Ok(path) => {
                self.status = format!("Saved {}", path.display());
                self.sync_hub(ctx, state, path);
            }
            Err(why) => self.failure = why,
        }
    }

    /// Sends the saved profile to the Hub when signed in. The Hub copy takes its wallpaper from
    /// beside the file, so the file is saved first.
    pub fn sync_hub(&mut self, ctx: &egui::Context, state: &mut AppState, path: PathBuf) {
        let (Some(_), Some(profile)) = (&state.hub_email, state.profile.clone()) else {
            return;
        };
        match self
            .hub
            .save(ctx, profile, path, self.typed.wifi_password())
        {
            Ok(assigned) => {
                if let Some(profile) = &mut state.profile
                    && profile.hub_id.is_none()
                {
                    profile.hub_id = assigned;
                }
            }
            Err(why) => self.failure = why,
        }
    }

    /// Saves to another file, taking the wallpaper along.
    fn save_as(&mut self, state: &mut AppState, path: &Path) {
        self.clear_messages();
        let wallpaper = state.profile_path.as_ref().and_then(|old| {
            let branding = &state.profile.as_ref()?.settings.branding;
            let name = branding.wallpaper.as_ref()?;
            (folder_of(old) != folder_of(path)).then(|| folder_of(old).join(name))
        });
        // The folder may belong to another profile, whose picture must not be replaced.
        if let Some(source) = &wallpaper
            && holds_another_wallpaper(folder_of(path), source)
        {
            "That folder already contains a different wallpaper. Please choose another folder."
                .clone_into(&mut self.failure);
            return;
        }
        // Files go first as well, for the same reason.
        if let (Some(old), Some(profile), None) =
            (&state.profile_path, &state.profile, &state.blocked)
            && let Err(error) = copy_files(old, path, &profile.files)
        {
            self.failure = error.to_string();
            return;
        }
        // The picture goes first: if it cannot be copied, the editor stays on the old file, which
        // has it. Nothing is copied while saving is blocked.
        let mut before = None;
        if let Some(source) = &wallpaper
            && state.blocked.is_none()
        {
            match copy_wallpaper(path, source) {
                Ok(name) => {
                    if let Some(profile) = &mut state.profile {
                        before = profile.settings.branding.wallpaper.replace(name);
                        state.wallpaper_revision += 1;
                    }
                }
                Err(why) => {
                    self.failure = why;
                    return;
                }
            }
        }
        match state.save_profile_to(path.to_owned()) {
            Ok(()) => self.status = format!("Saved {}", path.display()),
            Err(why) => {
                // The old file is still the one edited, so its picture keeps its name.
                if let (Some(profile), Some(name)) = (&mut state.profile, before) {
                    profile.settings.branding.wallpaper = Some(name);
                }
                self.failure = why;
            }
        }
    }

    /// Saves a copy of the profile in the Forge folder and makes that file the one being edited.
    fn save_in_forge_folder(&mut self, state: &mut AppState) {
        self.clear_messages();
        // The same refusals as every other save.
        if let Some(why) = &state.blocked {
            self.failure.clone_from(why);
            return;
        }
        let (Some(profile), Some(data)) = (&state.profile, state.data()) else {
            "The Forge folder could not be found.".clone_into(&mut self.failure);
            return;
        };
        // The wallpaper lies beside the file the profile was opened from: it goes along.
        let wallpaper = profile.settings.branding.wallpaper.as_ref().map(|name| {
            state
                .profile_path
                .as_ref()
                .map_or_else(|| PathBuf::from(name), |file| folder_of(file).join(name))
        });
        match crate::folder::save_in(data, profile, wallpaper.as_deref()) {
            Ok((path, saved)) => {
                // The files lie beside the file the profile was opened from: they go along.
                if let Some(old) = &state.profile_path
                    && let Err(error) = copy_files(old, &path, &saved.files)
                {
                    self.failure = error.to_string();
                    // The folder was made just now by this save, so nothing else is in it. A
                    // profile without its files must not be left to be opened later.
                    let _ = std::fs::remove_dir_all(folder_of(&path));
                    return;
                }
                self.status = format!("Saved {}", path.display());
                // The wallpaper of the copy may have another name than the one the editor had.
                state.use_profile(saved, Some(path));
            }
            Err(why) => self.failure = why,
        }
    }

    /// Copies a picture next to the profile, which is saved first so that it has a place.
    fn use_wallpaper(&mut self, ctx: &egui::Context, state: &mut AppState, source: &Path) {
        let added = state
            .save_profile()
            .and_then(|path| copy_wallpaper(&path, source));
        match added {
            Ok(name) => {
                if let Some(profile) = &mut state.profile {
                    profile.settings.branding.wallpaper = Some(name);
                    state.wallpaper_revision += 1;
                }
                match state.save_profile() {
                    Ok(path) => self.sync_hub(ctx, state, path),
                    Err(why) => self.wallpaper_failure = why,
                }
            }
            Err(why) => self.wallpaper_failure = why,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hub_notice_is_applied_only_for_the_signed_in_account() {
        let (me, other) = (Some("a@example.test"), Some("b@example.test"));
        let run = |listed, notice: &HubNotice| {
            let mut current = Some("old".to_owned());
            apply_notice(listed, me, notice, &mut current);
            current
        };
        assert_eq!(
            run(me, &HubNotice::Saved("new".to_owned())).as_deref(),
            Some("new")
        );
        assert_eq!(run(me, &HubNotice::NoneSaved), None);
        // An older Hub must not wipe what the profile has.
        assert_eq!(run(me, &HubNotice::Unknown).as_deref(), Some("old"));
        // The answer belongs to another account: nothing is copied.
        assert_eq!(
            run(other, &HubNotice::Saved("new".to_owned())).as_deref(),
            Some("old")
        );
    }

    #[test]
    fn the_preview_says_what_a_new_profile_leaves_empty() {
        let lines = summary(&Profile::template());
        let get = |label: &str| {
            lines
                .iter()
                .find(|(l, _)| *l == label)
                .map(|(_, v)| v.as_str())
        };
        assert_eq!(get("Team"), Some("Left to the stick"));
        assert_eq!(get("Site"), Some("\u{2014}"));
        assert_eq!(get("Screen recording"), Some("Off"));
        assert_eq!(get("Platform"), Some("Other"));
        assert_eq!(get("Wi-Fi"), Some("none"));
        assert_eq!(get("Other Wi-Fi networks"), Some("Blocked"));
        assert_eq!(get("Contestant sign-in"), Some("Not asked"));
    }

    fn picture(path: &Path, shade: u8) {
        image::RgbImage::from_pixel(4, 4, image::Rgb([shade; 3]))
            .save(path)
            .expect("picture");
    }

    /// A window state with a Forge folder of its own.
    fn sample() -> (tempfile::TempDir, AppState, Screen) {
        let data = tempfile::tempdir().expect("folder");
        let state = AppState::load(Some(data.path().to_owned()));
        (data, state, Screen::default())
    }

    #[test]
    fn a_preview_answer_fills_only_the_pop_up_that_asked_for_it() {
        let (_data, mut state, mut screen) = sample();
        let ctx = egui::Context::default();
        let open = |screen: &mut Screen| {
            screen.preview = Some(Preview {
                entry: Entry {
                    name: "Beta".to_owned(),
                    file: None,
                    hub_id: Some("b1".to_owned()),
                    default_for: Vec::new(),
                },
                lines: Vec::new(),
            });
        };
        let answer = |id: &str| Outcome::Previewed(id.to_owned(), Box::new(Profile::template()));
        let before = state.profile_revision;

        open(&mut screen);
        screen.take(&ctx, answer("other"), &mut state);
        assert_eq!(screen.preview.as_ref().expect("open").lines.len(), 0);
        screen.take(&ctx, answer("b1"), &mut state);
        assert_ne!(screen.preview.as_ref().expect("open").lines.len(), 0);
        screen.preview = None;
        screen.take(&ctx, answer("b1"), &mut state);
        assert!(screen.preview.is_none());
        assert_eq!(state.profile_revision, before);
    }

    #[test]
    fn a_renamed_profile_shows_its_new_name_in_the_saved_list_after_a_save() {
        let (_data, mut state, mut screen) = sample();
        let ctx = egui::Context::default();
        screen.save(&ctx, &mut state);
        screen.poll(&ctx, &mut state);
        "Beta".clone_into(&mut state.profile.as_mut().expect("profile").name);
        screen.poll(&ctx, &mut state);
        screen.save(&ctx, &mut state);
        screen.poll(&ctx, &mut state);
        assert_eq!(screen.local.len(), 1);
        assert_eq!(screen.local[0].name, "Beta");
    }

    #[test]
    fn a_profile_says_which_contests_start_from_it() {
        let local = Local {
            name: "beta".to_owned(),
            path: PathBuf::from("beta.json"),
            hub_id: Some("b1".to_owned()),
        };
        let on_hub = ProfileSummary {
            id: "b1".to_owned(),
            name: "Beta".to_owned(),
            default_for: vec!["RCPC".to_owned()],
        };
        let entries = merged(&[local], Some(&[on_hub]));
        assert_eq!(entries[0].default_for, ["RCPC"]);
    }

    #[test]
    fn a_profile_kept_here_and_on_the_hub_is_listed_once() {
        let local = |name: &str, hub_id: Option<&str>| Local {
            name: name.to_owned(),
            path: PathBuf::from(format!("{name}.json")),
            hub_id: hub_id.map(str::to_owned),
        };
        let hub = |id: &str, name: &str| ProfileSummary {
            id: id.to_owned(),
            name: name.to_owned(),
            default_for: Vec::new(),
        };
        let entries = merged(
            &[
                local("beta", Some("b1")),
                local("Alpha", Some("gone")),
                local("solo", None),
            ],
            Some(&[hub("b1", "beta"), hub("h2", "Hub only")]),
        );
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["Alpha", "beta", "Hub only", "solo"]);
        // An id the Hub no longer lists is not a copy on the Hub.
        assert_eq!(entries[0].hub_id, None);
        assert!(entries[1].file.is_some() && entries[1].hub_id.is_some());
        assert!(entries[2].file.is_none());
        // Before the Hub has answered, a local profile keeps its id and nothing is added.
        let before = merged(&[local("beta", Some("b1"))], None);
        assert_eq!(before.len(), 1);
        assert!(before[0].hub_id.is_some());
    }

    #[test]
    fn a_saved_profile_opens_again() {
        let (data, mut state, mut screen) = sample();
        state.profile.as_mut().expect("profile").name = "Finals".to_owned();
        screen.save(&egui::Context::default(), &mut state);
        let path = state.profile_path.clone().expect("saved");
        assert_eq!(screen.status, format!("Saved {}", path.display()));
        screen.create(&mut state);
        assert!(state.profile_path.is_none() && state.is_unsaved());
        screen.open(&mut state, path.clone());
        assert_eq!(state.profile.as_ref().expect("profile").name, "Finals");
        assert!(!state.is_unsaved());
        screen.open(&mut state, data.path().join("missing.json"));
        assert_ne!(screen.failure, "");
        assert_eq!(state.profile_path, Some(path));
    }

    #[test]
    fn choosing_a_wallpaper_saves_the_profile_first() {
        let (data, mut state, mut screen) = sample();
        let source = data.path().join("source.png");
        picture(&source, 1);
        screen.use_wallpaper(&egui::Context::default(), &mut state, &source);
        assert_eq!(screen.wallpaper_failure, "");
        let path = state.profile_path.clone().expect("saved");
        assert!(folder_of(&path).join("wallpaper.png").is_file());
        assert!(
            !state.is_unsaved(),
            "the chosen wallpaper is saved to the profile file"
        );
        let reloaded = Profile::load(&path).expect("reloaded");
        assert_eq!(
            reloaded.settings.branding.wallpaper.as_deref(),
            Some("wallpaper.png")
        );
    }

    #[test]
    fn save_as_takes_the_wallpaper_along_and_replaces_no_other() {
        let (data, mut state, mut screen) = sample();
        let ctx = egui::Context::default();
        let source = data.path().join("source.png");
        picture(&source, 1);
        screen.use_wallpaper(&ctx, &mut state, &source);
        let first = state.profile_path.clone();

        let other = tempfile::tempdir().expect("folder");
        let theirs = other.path().join("wallpaper.png");
        picture(&theirs, 2);
        let before = std::fs::read(&theirs).expect("picture");
        screen.save_as(&mut state, &other.path().join("p.json"));
        assert!(screen.failure.contains("a different wallpaper"));
        assert!(!other.path().join("p.json").exists());
        assert_eq!(std::fs::read(&theirs).expect("picture"), before);
        assert_eq!(state.profile_path, first);

        let free = tempfile::tempdir().expect("folder");
        screen.save_as(&mut state, &free.path().join("p.json"));
        assert_eq!(screen.failure, "");
        assert!(free.path().join("wallpaper.png").is_file());
        assert!(!state.is_unsaved());
    }

    #[test]
    fn save_as_takes_the_files_along_and_replaces_no_other() {
        let (data, mut state, mut screen) = sample();
        let ctx = egui::Context::default();
        let source = data.path().join("handout.pdf");
        std::fs::write(&source, b"%PDF").expect("source");
        let first = state.save_profile().expect("saved");
        ck_admin_core::add_file(
            &first,
            state.profile.as_mut().expect("profile"),
            &source,
            ck_protocol::FileTarget::Desktop,
            1024,
        )
        .expect("added");
        screen.poll(&ctx, &mut state);

        let free = tempfile::tempdir().expect("folder");
        screen.save_as(&mut state, &free.path().join("contest-profile.json"));
        assert_eq!(screen.failure, "");
        assert_eq!(
            std::fs::read(free.path().join("files/handout.pdf")).expect("copied"),
            b"%PDF"
        );

        // A folder with another profile's file of that name is refused, and the editor stays put.
        let other = tempfile::tempdir().expect("folder");
        std::fs::create_dir(other.path().join("files")).expect("files");
        std::fs::write(other.path().join("files/handout.pdf"), b"theirs").expect("theirs");
        let before = state.profile_path.clone();
        screen.save_as(&mut state, &other.path().join("contest-profile.json"));
        assert!(
            screen.failure.contains("different file"),
            "{}",
            screen.failure
        );
        assert_eq!(state.profile_path, before);
    }

    #[test]
    fn a_failed_wallpaper_copy_leaves_the_editor_on_the_old_file() {
        let (data, mut state, mut screen) = sample();
        let ctx = egui::Context::default();
        let source = data.path().join("source.png");
        picture(&source, 1);
        screen.use_wallpaper(&ctx, &mut state, &source);
        let first = state.profile_path.clone().expect("saved");
        std::fs::remove_file(folder_of(&first).join("wallpaper.png")).expect("removed");

        let free = tempfile::tempdir().expect("folder");
        screen.save_as(&mut state, &free.path().join("p.json"));
        assert_ne!(screen.failure, "");
        assert!(!free.path().join("p.json").exists());
        assert_eq!(state.profile_path, Some(first));
    }

    #[test]
    fn choosing_a_link_to_the_wallpaper_keeps_the_picture() {
        let (data, mut state, mut screen) = sample();
        let ctx = egui::Context::default();
        let source = data.path().join("source.png");
        picture(&source, 1);
        screen.use_wallpaper(&ctx, &mut state, &source);
        let folder = folder_of(state.profile_path.as_ref().expect("saved")).to_owned();
        let link = folder.join("link.png");
        std::fs::hard_link(folder.join("wallpaper.png"), &link).expect("link");

        screen.use_wallpaper(&ctx, &mut state, &link);
        assert_eq!(screen.wallpaper_failure, "");
        assert_eq!(
            std::fs::read(folder.join("wallpaper.png")).expect("picture"),
            std::fs::read(&source).expect("picture")
        );
    }

    #[test]
    fn the_check_does_not_ask_for_a_server_address_and_reports_the_key_window() {
        let mut profile = Profile::template();
        assert_eq!(checked(&profile), (Vec::new(), Vec::new()));
        profile.stick_key_window = Some(ck_admin_core::StickKeyWindow {
            valid_from: String::new(),
            valid_until: String::new(),
        });
        assert_eq!(checked(&profile).0.len(), 1);
    }
}
