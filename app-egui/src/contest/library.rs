//! The page "Files": what the Hub's library offers for sticks, read from the Hub.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use ck_admin_core::{
    HUB_URL, LibraryDoc, MAX_UPLOAD_BYTES, contest_picks, download_library_doc, list_library,
    save_contest_picks, upload_library_doc, vault,
};
use ck_protocol::MAX_DOC_PACKAGES;
use eframe::egui::{self, Context, Ui};

use crate::kit::{self, Icon, ListRow, Pick};
use crate::make::format;
use crate::state::AppState;
use crate::widgets::{self, Btn, Input, Tone};

/// What the Hub answered, from a thread.
enum Event {
    Docs(Result<Vec<LibraryDoc>, String>),
    /// The picks of a contest; none when the Hub has no such contest.
    Picks(String, Result<Option<Vec<String>>, String>),
    Saved(String, Vec<String>, Result<(), String>),
    /// A file downloaded for the system viewer.
    Previewed(Result<std::path::PathBuf, String>),
    /// A file from this computer was added to the library, or the Hub said why not.
    Added(Result<(), String>),
}

/// The languages a file can be for, as the Hub names them.
const LANGUAGES: [(&str, &str); 3] = [("c", "C"), ("cpp", "C++"), ("python3", "Python")];

/// The dialog that asks for a title and languages before a picked file goes to the Hub.
struct Adding {
    path: std::path::PathBuf,
    title: String,
    languages: [bool; 3],
    busy: bool,
    failure: String,
}

/// What is known about the files picked for the open profile's contest.
#[derive(Debug, PartialEq, Eq)]
enum Picks {
    /// Not asked yet, or the question is on its way.
    Waiting,
    /// The Hub has no contest of this name.
    NotOnHub,
    Failed(String),
    Known(Vec<String>),
}

pub struct Library {
    docs: Option<Vec<LibraryDoc>>,
    loading: bool,
    failure: String,
    /// The account the list was asked for; another account asks again.
    asked_for: Option<String>,
    asked_org: Option<String>,
    /// The account and contest the picks were asked for.
    picks_for: Option<(Option<String>, String)>,
    picks: Picks,
    /// The ids ticked in the picker; none while nothing was changed.
    draft: Option<Vec<String>>,
    /// The documents of the profile's language were ticked for the contest already.
    preticked: bool,
    saving: bool,
    /// The file being downloaded for the viewer, so its eye shows it is busy.
    previewing: Option<String>,
    /// What the last save did.
    saved: String,
    save_failure: String,
    adding: Option<Adding>,
    events: Receiver<Event>,
    sender: Sender<Event>,
}

impl Default for Library {
    fn default() -> Self {
        let (sender, events) = channel();
        Self {
            docs: None,
            loading: false,
            failure: String::new(),
            asked_for: None,
            asked_org: None,
            picks_for: None,
            picks: Picks::Waiting,
            draft: None,
            preticked: false,
            saving: false,
            previewing: None,
            saved: String::new(),
            save_failure: String::new(),
            adding: None,
            events,
            sender,
        }
    }
}

/// Runs `ask` on a thread with the Hub session of the vault, and sends what comes of it.
fn ask_hub<T: Send + 'static>(
    ctx: &Context,
    sender: &Sender<Event>,
    ask: impl FnOnce(&ck_admin_core::HubSession) -> Result<T, ck_admin_core::Error> + Send + 'static,
    event: impl FnOnce(Result<T, String>) -> Event + Send + 'static,
) {
    let (sender, ctx) = (sender.clone(), ctx.clone());
    thread::spawn(move || {
        let answer = vault::load()
            .ok_or_else(|| "Please sign in to the Hub first.".to_owned())
            .and_then(|session| {
                vault::forget_ended(&session, ask(&session)).map_err(|error| error.to_string())
            });
        // The window may be gone by now; then nobody needs the answer.
        let _ = sender.send(event(answer));
        ctx.request_repaint();
    });
}

/// The contest chosen for the next write, when it has a name.
fn contest_of(state: &AppState) -> Option<String> {
    let name = state.pick.contest.name.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

impl Library {
    pub fn count(&self) -> Option<usize> {
        self.docs.as_ref().map(Vec::len).filter(|count| *count > 0)
    }

    /// Takes the Hub's answers, and asks again when the account or the contest changes.
    pub fn poll(&mut self, ctx: &Context, state: &AppState) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Docs(answer) => {
                    self.loading = false;
                    match answer {
                        Ok(docs) => {
                            self.failure.clear();
                            self.docs = Some(docs);
                        }
                        Err(why) => self.failure = why,
                    }
                }
                Event::Picks(contest, answer) => {
                    // The contest may have changed since the question.
                    if self.picks_for.as_ref().map(|(_, c)| c) == Some(&contest) {
                        self.picks = match answer {
                            Ok(Some(ids)) => Picks::Known(ids),
                            Ok(None) => Picks::NotOnHub,
                            Err(why) => Picks::Failed(why),
                        };
                    }
                }
                Event::Previewed(Ok(path)) => {
                    self.previewing = None;
                    if let Err(error) = open::that(&path) {
                        self.failure = format!("The file could not be opened: {error}");
                    }
                }
                Event::Previewed(Err(why)) => {
                    self.previewing = None;
                    self.failure = why;
                }
                Event::Added(Ok(())) => {
                    self.adding = None;
                    self.loading = false;
                    self.refresh(ctx);
                }
                Event::Added(Err(why)) => {
                    if let Some(adding) = &mut self.adding {
                        adding.busy = false;
                        adding.failure = why;
                    }
                }
                Event::Saved(contest, submitted, answer) => {
                    self.saving = false;
                    match answer {
                        Ok(()) => {
                            self.save_failure.clear();
                            self.saved = format!("Saved the files of {contest}.");
                            if self.picks_for.as_ref().map(|(_, c)| c) == Some(&contest) {
                                self.picks = Picks::Known(submitted.clone());
                                if self.draft.as_ref() == Some(&submitted) {
                                    self.draft = None;
                                }
                            }
                        }
                        Err(why) => self.save_failure = why,
                    }
                }
            }
        }
        let org = state.hub_org.as_ref().map(|(slug, _)| slug.clone());
        if self.asked_for != state.hub_email || self.asked_org != org {
            self.asked_for.clone_from(&state.hub_email);
            self.asked_org = org;
            self.docs = None;
            self.failure.clear();
            if state.hub_email.is_some() {
                self.refresh(ctx);
            }
        }
        self.pretick(state);
        let wanted = (
            state.hub_email.clone(),
            contest_of(state).unwrap_or_default(),
        );
        if self.picks_for.as_ref() != Some(&wanted) {
            self.picks_for = Some(wanted);
            self.ask_picks(ctx);
        }
    }

    /// A contest with no picks yet starts with the documents of the profile's language ticked, to
    /// be saved or changed by the admin. Only once, so ticking everything off sticks.
    fn pretick(&mut self, state: &AppState) {
        let language = state
            .profile
            .as_ref()
            .and_then(|p| p.settings.language.as_deref())
            .map(ck_admin_core::language_name);
        if let (Picks::Known(ids), Some(docs), Some(language)) = (&self.picks, &self.docs, language)
            && ids.is_empty()
            && !self.preticked
            && self.draft.is_none()
        {
            self.preticked = true;
            let ticked = docs_of_language(docs, &language);
            self.draft = (!ticked.is_empty()).then_some(ticked);
        }
    }

    /// Asks the Hub for the picks of the contest in `picks_for`.
    fn ask_picks(&mut self, ctx: &Context) {
        self.picks = Picks::Waiting;
        self.draft = None;
        self.preticked = false;
        self.saved.clear();
        self.save_failure.clear();
        let Some((Some(_), contest)) = self.picks_for.clone().filter(|(_, c)| !c.is_empty()) else {
            return;
        };
        let name = contest.clone();
        ask_hub(
            ctx,
            &self.sender,
            move |session| contest_picks(HUB_URL, session, &name),
            move |answer| Event::Picks(contest, answer),
        );
    }

    pub fn refresh(&mut self, ctx: &Context) {
        if self.loading {
            return;
        }
        self.loading = true;
        ask_hub(
            ctx,
            &self.sender,
            |session| list_library(HUB_URL, session),
            Event::Docs,
        );
        // The picks come with the list.
        if self.picks_for.is_some() {
            self.ask_picks(ctx);
        }
    }

    /// The pictured state of the Hub's answers, for the pictures of the window.
    #[cfg(test)]
    pub fn sample(&mut self, email: &str, contest: &str, docs: Vec<LibraryDoc>, picked: &[&str]) {
        self.asked_for = Some(email.to_owned());
        self.picks_for = Some((Some(email.to_owned()), contest.to_owned()));
        self.docs = Some(docs);
        self.picks = Picks::Known(picked.iter().map(|id| (*id).to_owned()).collect());
    }

    /// Asks for a file on this computer, then for its title and languages.
    pub fn add_from_computer(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter(
                "Documents and pictures",
                &["md", "html", "htm", "txt", "pdf", "png", "jpg", "jpeg"],
            )
            .pick_file()
        else {
            return;
        };
        let title = path
            .file_stem()
            .map_or_default(|stem| stem.to_string_lossy().into_owned());
        self.adding = Some(Adding {
            path,
            title,
            languages: [false; 3],
            busy: false,
            failure: String::new(),
        });
    }

    /// The dialog of a file about to be added to the Hub's library.
    pub fn dialog(&mut self, ctx: &Context) {
        let Some(adding) = &mut self.adding else {
            return;
        };
        let too_big = std::fs::metadata(&adding.path).is_ok_and(|m| m.len() > MAX_UPLOAD_BYTES);
        let name = adding
            .path
            .file_name()
            .map_or_default(|n| n.to_string_lossy().into_owned());
        let busy = adding.busy;
        // One frame behind the typing, which is fine for a button.
        let ready = !busy && !too_big && !adding.title.trim().is_empty();
        let (mut upload, mut cancel) = (false, false);
        let ((), (), closed, _) = widgets::dialog_parts(
            ctx,
            "add-library-file",
            440.0,
            "Add to the Hub library",
            false,
            |ui| {
                widgets::hint(
                    ui,
                    &format!("{name}. It will be shared with every contest of your organization."),
                );
                widgets::field(ui, "Title", None, None, |ui, id| {
                    Input::new(&mut adding.title).show(ui).labelled_by(id);
                });
                widgets::strong(ui, "Languages (none means all)");
                for (on, (_, label)) in adding.languages.iter_mut().zip(LANGUAGES) {
                    widgets::check(ui, on, label);
                }
                if too_big {
                    widgets::note(ui, Tone::Error, "The Hub takes files up to 8 MB.");
                }
                widgets::note(ui, Tone::Error, &adding.failure);
            },
            |ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    upload = Btn::new("Upload")
                        .primary()
                        .enabled(ready)
                        .show(ui)
                        .clicked();
                    cancel = Btn::new("Cancel").enabled(!busy).show(ui).clicked();
                });
            },
            true,
        );
        if (cancel || closed) && !adding.busy {
            self.adding = None;
        } else if upload {
            adding.busy = true;
            adding.failure.clear();
            let (path, title) = (adding.path.clone(), adding.title.clone());
            let languages: Vec<String> = adding
                .languages
                .iter()
                .zip(LANGUAGES)
                .filter(|(on, _)| **on)
                .map(|(_, (code, _))| (*code).to_owned())
                .collect();
            ask_hub(
                ctx,
                &self.sender,
                move |session| upload_library_doc(HUB_URL, session, &path, &title, &languages),
                Event::Added,
            );
        }
    }

    /// Downloads a file with the Forge's own Hub session and opens it in the viewer of this
    /// computer, so the session never appears in an address.
    fn preview(&mut self, doc: LibraryDoc, ctx: &Context) {
        self.failure.clear();
        self.previewing = Some(doc.id.clone());
        let folder = std::env::temp_dir().join("ck-forge-preview");
        ask_hub(
            ctx,
            &self.sender,
            move |session| download_library_doc(HUB_URL, session, &doc, &folder),
            Event::Previewed,
        );
    }

    /// The eye of a row: opens the file in the viewer; archives cannot be read here.
    fn eye(&mut self, ui: &mut Ui, doc: &LibraryDoc, ctx: &Context) {
        let label = if doc.can_preview() {
            "Open the file"
        } else {
            "Archives cannot be previewed"
        };
        if self.previewing.as_deref() == Some(doc.id.as_str()) {
            let size = ui.spacing().interact_size.y;
            ui.add_sized([size, size], egui::Spinner::new().size(14.0))
                .on_hover_text("Downloading the file");
            return;
        }
        let eye = ui
            .add_enabled_ui(doc.can_preview() && self.previewing.is_none(), |ui| {
                kit::icon_button(ui, Icon::Eye, label)
            })
            .inner;
        if eye.clicked() {
            self.preview(doc.clone(), ctx);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, state: &AppState) {
        if state.hub_email.is_none() {
            widgets::note(
                ui,
                Tone::Warn,
                "Please sign in to the Hub to see its files.",
            );
            return;
        }
        if !self.failure.is_empty() {
            widgets::note(ui, Tone::Error, &self.failure);
        }
        let Some(docs) = &self.docs else {
            if self.loading {
                widgets::skeleton(ui, &[(1.0, 36.0), (1.0, 36.0)]);
            }
            return;
        };
        if docs.is_empty() {
            widgets::hint(ui, "The Hub offers no files yet.");
            return;
        }
        let docs = docs.clone();
        let ctx = ui.ctx().clone();
        kit::group(ui, |ui| {
            for (n, (language, members)) in by_language(&docs).into_iter().enumerate() {
                if n > 0 {
                    kit::row_line(ui);
                }
                group_title(ui, &language);
                for (at, doc) in members.into_iter().map(|at| &docs[at]).enumerate() {
                    if at > 0 {
                        kit::row_line(ui);
                    }
                    let sub = doc.description.as_deref().unwrap_or(&doc.filename);
                    let (_, ()) = ListRow::new(&doc.name, sub).show(ui, |ui| {
                        self.eye(ui, doc, &ctx);
                        ui.add_space(8.0);
                        widgets::hint(ui, &format::bytes(doc.size));
                    });
                }
            }
        });
    }

    /// The picker of the page "Base image": the Hub's files, ticked for the contest.
    pub fn picker(&mut self, ui: &mut Ui, state: &AppState, ctx: &Context) {
        let note = match &self.picks {
            Picks::Known(_) => format!("{} picked", self.picked_count()),
            _ => String::new(),
        };
        kit::section_label_note(ui, "Documents", &note);
        let local = state.profile.as_ref().map_or(0, |p| p.files.len());
        let max_picks = MAX_DOC_PACKAGES.min(ck_protocol::MAX_STICK_FILES.saturating_sub(local));
        kit::group(ui, |ui| {
            self.picker_rows(ui, state, ctx, "", usize::MAX, max_picks, |_, _| {});
            self.picker_footer(ui, state, ctx);
        });
        self.picker_notes(ui);
    }

    /// The ids picked for the contest now, saved or not.
    fn current_picks(&self) -> Vec<String> {
        match (&self.draft, &self.picks) {
            (Some(ids), _) | (None, Picks::Known(ids)) => ids.clone(),
            _ => Vec::new(),
        }
    }

    /// How many Hub files are picked for the stick.
    pub fn picked_count(&self) -> usize {
        self.current_picks().len()
    }

    /// The size of the Hub files picked for the stick, counted like the files from this computer.
    pub fn picked_bytes(&self) -> u64 {
        let picks = self.current_picks();
        let docs = self.docs.as_deref().unwrap_or_default();
        docs.iter()
            .filter(|doc| picks.contains(&doc.id))
            .map(|doc| doc.size)
            .sum()
    }

    /// Whether a save of the contest's picks is in flight.
    pub fn is_saving(&self) -> bool {
        self.saving
    }

    /// Why the Hub's files cannot be added now, or none.
    pub fn cannot_add(&self, state: &AppState) -> Option<String> {
        let contest = contest_of(state);
        self.cannot_pick(state, contest.as_deref())
            .or_else(|| match &self.picks {
                Picks::Known(_) => None,
                Picks::Failed(why) => Some(why.clone()),
                _ => Some("Asking the Hub\u{2026}".to_owned()),
            })
    }

    /// The rows of the dialog "Add a file", tab "From the Hub library": the files not picked yet that
    /// match `search`, by language, with a box each. `room` is how many more a stick takes.
    pub fn addable_rows(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        search: &str,
        ticked: &mut Vec<String>,
        room: usize,
    ) {
        let Some(docs) = self.docs.clone() else {
            return;
        };
        let picked = self.current_picks();
        let docs: Vec<LibraryDoc> = docs
            .into_iter()
            .filter(|doc| !picked.contains(&doc.id) && found(search, doc))
            .collect();
        if docs.is_empty() {
            row_text(ui, "Nothing more to add.");
            return;
        }
        for (language, members) in by_language(&docs) {
            group_title(ui, &language);
            for (at, doc) in members.into_iter().map(|at| &docs[at]).enumerate() {
                if at > 0 {
                    kit::row_line(ui);
                }
                let on = ticked.contains(&doc.id);
                let sub = doc.description.as_deref().unwrap_or(&doc.filename);
                let (response, ()) = ListRow::new(&doc.name, sub)
                    .pick(Pick::Box)
                    .selected(on)
                    .plain()
                    .dim(!on && ticked.len() >= room)
                    .show(ui, |ui| {
                        self.eye(ui, doc, ctx);
                        ui.add_space(8.0);
                        widgets::hint(ui, &format::bytes(doc.size));
                    });
                if response.clicked() {
                    if let Some(at) = ticked.iter().position(|id| *id == doc.id) {
                        ticked.remove(at);
                    } else if ticked.len() < room {
                        ticked.push(doc.id.clone());
                    }
                }
            }
        }
    }

    /// Picks `ids` too and saves the picks for the contest.
    pub fn add_picks(&mut self, ctx: &Context, state: &AppState, ids: &[String]) {
        let Some(contest) = contest_of(state) else {
            return;
        };
        let mut all = self.current_picks();
        let new: Vec<String> = ids.iter().filter(|id| !all.contains(id)).cloned().collect();
        all.extend(new);
        self.draft = Some(all);
        self.saved.clear();
        self.save_draft(ctx, &contest);
    }

    /// The rows of the picker of the profile's Advanced tab: the Hub's files, ticked for the
    /// profile's contest, those matching `search`, then what `extra` draws (the files from this
    /// computer). `max_picks` caps how many Hub files can be ticked (combining the Hub and total
    /// stick limits). The caller puts them in a scroll area.
    #[allow(clippy::too_many_arguments)]
    pub fn picker_rows(
        &mut self,
        ui: &mut Ui,
        state: &AppState,
        ctx: &Context,
        search: &str,
        mut budget: usize,
        max_picks: usize,
        extra: impl FnOnce(&mut Ui, &mut usize),
    ) {
        let contest = contest_of(state);
        self.hub_rows(
            ui,
            state,
            contest.as_deref(),
            ctx,
            search,
            &mut budget,
            max_picks,
        );
        extra(ui, &mut budget);
    }

    #[allow(clippy::too_many_arguments)]
    fn hub_rows(
        &mut self,
        ui: &mut Ui,
        state: &AppState,
        contest: Option<&str>,
        ctx: &Context,
        search: &str,
        budget: &mut usize,
        max_picks: usize,
    ) {
        if let Some(why) = self.cannot_pick(state, contest) {
            row_text(ui, &why);
            // Without a contest the list can still be read, and its files opened.
            if contest.is_none() && state.hub_email.is_some() {
                self.browse(ui, ctx, search, budget);
            }
            return;
        }
        let Some(contest) = contest else { return };
        match &self.picks {
            Picks::Waiting => row_text(ui, "Asking the Hub\u{2026}"),
            Picks::NotOnHub => row_text(
                ui,
                &format!(
                    "The Hub has no contest named \"{contest}\", so files cannot be picked for it."
                ),
            ),
            Picks::Failed(why) => {
                let why = why.clone();
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    widgets::note(ui, Tone::Error, &why);
                });
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    if Btn::new("Try again").small().show(ui).clicked() {
                        self.ask_picks(ctx);
                    }
                });
                ui.add_space(6.0);
            }
            Picks::Known(_) => self.tick_rows(ui, ctx, search, budget, max_picks),
        }
    }

    /// The row under the picker with "Save picks"; nothing while the Hub's list cannot be picked from.
    pub fn picker_footer(&mut self, ui: &mut Ui, state: &AppState, ctx: &Context) {
        let contest = contest_of(state);
        if self.cannot_pick(state, contest.as_deref()).is_some()
            || !matches!(self.picks, Picks::Known(_))
        {
            return;
        }
        if let Some(contest) = contest {
            self.save_row(ui, &contest, ctx);
        }
    }

    /// What the last save of the picks said.
    pub fn picker_notes(&self, ui: &mut Ui) {
        if !self.save_failure.is_empty() {
            widgets::note(ui, Tone::Error, &self.save_failure);
        } else if !self.saved.is_empty() {
            widgets::note(ui, Tone::Ok, &self.saved);
        }
    }

    /// Why files cannot be picked now, in words, or none.
    fn cannot_pick(&self, state: &AppState, contest: Option<&str>) -> Option<String> {
        if state.hub_email.is_none() {
            return Some("Sign in to the Hub to pick documents.".to_owned());
        }
        if contest.is_none() {
            return Some(
                "Choose a contest in the first step. Documents are picked for a contest."
                    .to_owned(),
            );
        }
        match &self.docs {
            None if self.loading => Some("Asking the Hub\u{2026}".to_owned()),
            None => Some(if self.failure.is_empty() {
                "The Hub has not listed its files yet.".to_owned()
            } else {
                self.failure.clone()
            }),
            Some(docs) if docs.is_empty() => Some("The Hub offers no files yet.".to_owned()),
            Some(_) => None,
        }
    }

    /// The files grouped by language, to read and open but not to pick.
    fn browse(&mut self, ui: &mut Ui, ctx: &Context, search: &str, budget: &mut usize) {
        let Some(docs) = self.docs.clone() else {
            return;
        };
        for (language, members) in by_language(&docs) {
            let members: Vec<usize> = members
                .into_iter()
                .filter(|at| found(search, &docs[*at]))
                .collect();
            if members.is_empty() || *budget == 0 {
                continue;
            }
            group_title(ui, &language);
            for (at, doc) in members.into_iter().map(|at| &docs[at]).enumerate() {
                if *budget == 0 {
                    break;
                }
                *budget -= 1;
                if at > 0 {
                    kit::row_line(ui);
                }
                let sub = doc.description.as_deref().unwrap_or(&doc.filename);
                let (_, ()) = ListRow::new(&doc.name, sub).show(ui, |ui| {
                    self.eye(ui, doc, ctx);
                    ui.add_space(8.0);
                    widgets::hint(ui, &format::bytes(doc.size));
                });
            }
        }
    }

    fn tick_rows(
        &mut self,
        ui: &mut Ui,
        ctx: &Context,
        search: &str,
        budget: &mut usize,
        max_picks: usize,
    ) {
        let Picks::Known(known) = &self.picks else {
            return;
        };
        let mut ids = self.draft.clone().unwrap_or_else(|| known.clone());
        let changed_from = known.clone();
        let Some(docs) = self.docs.clone() else {
            return;
        };
        let full = ids.len() >= max_picks.min(MAX_DOC_PACKAGES);
        let mut toggled = None;
        for (language, members) in by_language(&docs) {
            let members: Vec<usize> = members
                .into_iter()
                .filter(|at| found(search, &docs[*at]))
                .collect();
            if members.is_empty() || *budget == 0 {
                continue;
            }
            group_title(ui, &language);
            for (at, doc) in members.into_iter().map(|at| &docs[at]).enumerate() {
                if *budget == 0 {
                    break;
                }
                *budget -= 1;
                if at > 0 {
                    kit::row_line(ui);
                }
                let on = ids.contains(&doc.id);
                let sub = doc.description.as_deref().unwrap_or(&doc.filename);
                // A full list can only lose files.
                let (response, ()) = ListRow::new(&doc.name, sub)
                    .pick(Pick::Box)
                    .selected(on)
                    .plain()
                    .dim(full && !on)
                    .show(ui, |ui| {
                        self.eye(ui, doc, ctx);
                        ui.add_space(8.0);
                        widgets::hint(ui, &format::bytes(doc.size));
                    });
                if response.clicked() && (on || !full) {
                    toggled = Some(doc.id.clone());
                }
            }
        }
        if let Some(id) = toggled {
            if let Some(at) = ids.iter().position(|picked| *picked == id) {
                ids.remove(at);
            } else {
                ids.push(id);
            }
            self.draft = (ids != changed_from).then(|| ids.clone());
            self.saved.clear();
        }
    }

    /// Sends the ticked files of the draft to the Hub as the picks of `contest`.
    fn save_draft(&mut self, ctx: &Context, contest: &str) {
        if self.saving {
            return;
        }
        let Some(ids) = self.draft.clone() else {
            return;
        };
        self.saving = true;
        self.save_failure.clear();
        let name = contest.to_owned();
        let submitted = ids.clone();
        ask_hub(
            ctx,
            &self.sender,
            {
                let name = name.clone();
                move |session| save_contest_picks(HUB_URL, session, &name, &ids)
            },
            move |answer| Event::Saved(name, submitted, answer),
        );
    }

    fn save_row(&mut self, ui: &mut Ui, contest: &str, ctx: &Context) {
        kit::row_line(ui);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            let dirty = self.draft.is_some();
            let save = Btn::new("Save picks")
                .small()
                .primary()
                .enabled(dirty && !self.saving)
                .show(ui);
            if save.clicked() {
                self.save_draft(ctx, contest);
            }
            widgets::hint(
                ui,
                &format!("For the contest {contest}. The stick gets them when it is written."),
            );
        });
        ui.add_space(4.0);
    }
}

/// Whether the search lets a file of the Hub through.
fn found(search: &str, doc: &LibraryDoc) -> bool {
    super::lists::matches(search, &[&doc.name, &doc.filename])
}

/// The ids of the files made for `language`, at most as many as a stick takes.
fn docs_of_language(docs: &[LibraryDoc], language: &str) -> Vec<String> {
    docs.iter()
        .filter(|doc| doc.languages.iter().any(|l| l == language))
        .take(MAX_DOC_PACKAGES)
        .map(|doc| doc.id.clone())
        .collect()
}

/// The positions of the files under their first language, in the order the languages first appear;
/// a file for every language goes under "All languages".
fn by_language(docs: &[LibraryDoc]) -> Vec<(String, Vec<usize>)> {
    let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
    for (at, doc) in docs.iter().enumerate() {
        let language = doc
            .languages
            .first()
            .map_or("All languages", String::as_str);
        match groups.iter_mut().find(|(name, _)| name == language) {
            Some((_, members)) => members.push(at),
            None => groups.push((language.to_owned(), vec![at])),
        }
    }
    groups
}

/// A group's name: small grey capitals on a light band.
pub(super) fn group_title(ui: &mut Ui, language: &str) {
    let t = crate::theme::tokens(ui.ctx());
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 0.0, t.c.soft);
    ui.painter().text(
        egui::pos2(rect.left() + 14.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        language.to_uppercase(),
        crate::theme::font(crate::theme::Weight::Semibold, t.s.hint),
        t.c.muted,
    );
}

fn row_text(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        widgets::hint(ui, text);
    });
    ui.add_space(6.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_contest_without_picks_starts_with_the_documents_of_the_language() {
        let doc = |id: &str, languages: &[&str]| LibraryDoc {
            id: id.to_owned(),
            name: id.to_owned(),
            filename: format!("{id}.pdf"),
            size: 1,
            languages: languages.iter().map(|l| (*l).to_owned()).collect(),
            description: None,
        };
        let docs = [
            doc("guide", &["C++"]),
            doc("start", &[]),
            doc("py", &["Python"]),
        ];
        assert_eq!(docs_of_language(&docs, "C++"), ["guide"]);
        assert_eq!(docs_of_language(&docs, "Rust").len(), 0);
    }

    #[test]
    fn files_are_grouped_under_their_first_language() {
        let doc = |name: &str, languages: &[&str]| LibraryDoc {
            id: name.to_owned(),
            name: name.to_owned(),
            filename: format!("{name}.pdf"),
            size: 1,
            languages: languages.iter().map(|l| (*l).to_owned()).collect(),
            description: None,
        };
        let docs = [
            doc("a", &["C++"]),
            doc("b", &[]),
            doc("c", &["Python", "C++"]),
            doc("d", &["C++"]),
        ];
        assert_eq!(
            by_language(&docs),
            [
                ("C++".to_owned(), vec![0, 3]),
                ("All languages".to_owned(), vec![1]),
                ("Python".to_owned(), vec![2]),
            ]
        );
    }

    #[test]
    fn completing_a_save_keeps_newer_draft_edits() {
        let ctx = Context::default();
        let mut state = AppState::load(None);
        state.pick.contest.name = "round-1".to_owned();
        let mut library = Library {
            picks_for: Some((None, "round-1".to_owned())),
            picks: Picks::Known(vec!["a".to_owned()]),
            draft: Some(vec!["a".to_owned(), "b".to_owned(), "c".to_owned()]),
            saving: true,
            ..Library::default()
        };
        library
            .sender
            .send(Event::Saved(
                "round-1".to_owned(),
                vec!["a".to_owned(), "b".to_owned()],
                Ok(()),
            ))
            .expect("send");
        library.poll(&ctx, &state);
        assert!(!library.saving);
        assert_eq!(
            library.picks,
            Picks::Known(vec!["a".to_owned(), "b".to_owned()])
        );
        assert_eq!(
            library.draft,
            Some(vec!["a".to_owned(), "b".to_owned(), "c".to_owned()])
        );
    }
}
