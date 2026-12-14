//! The page "Files": what the Hub's library offers for sticks, read from the Hub.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use ck_admin_core::{
    HUB_URL, LibraryDoc, contest_doc_url, contest_picks, list_library, save_contest_picks, vault,
};
use ck_protocol::MAX_DOC_PACKAGES;
use eframe::egui::{Context, Ui};

use crate::kit::{self, Icon, ListRow, Pick};
use crate::make::format;
use crate::state::AppState;
use crate::widgets::{self, Btn, Tone};

/// What the Hub answered, from a thread.
enum Event {
    Docs(Result<Vec<LibraryDoc>, String>),
    /// The picks of a contest; none when the Hub has no such contest.
    Picks(String, Result<Option<Vec<String>>, String>),
    Saved(String, Result<(), String>),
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
    /// The account and contest the picks were asked for.
    picks_for: Option<(Option<String>, String)>,
    picks: Picks,
    /// The ids ticked in the picker; none while nothing was changed.
    draft: Option<Vec<String>>,
    saving: bool,
    /// What the last save did.
    saved: String,
    save_failure: String,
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
            picks_for: None,
            picks: Picks::Waiting,
            draft: None,
            saving: false,
            saved: String::new(),
            save_failure: String::new(),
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
                Event::Saved(contest, answer) => {
                    self.saving = false;
                    match answer {
                        Ok(()) => {
                            self.save_failure.clear();
                            self.saved = format!("Saved the files of {contest}.");
                            if let Some(ids) = self.draft.take() {
                                self.picks = Picks::Known(ids);
                            }
                        }
                        Err(why) => self.save_failure = why,
                    }
                }
            }
        }
        if self.asked_for != state.hub_email {
            self.asked_for.clone_from(&state.hub_email);
            self.docs = None;
            self.failure.clear();
            if state.hub_email.is_some() {
                self.refresh(ctx);
            }
        }
        let wanted = (
            state.hub_email.clone(),
            contest_of(state).unwrap_or_default(),
        );
        if self.picks_for.as_ref() != Some(&wanted) {
            self.picks_for = Some(wanted);
            self.ask_picks(ctx);
        }
    }

    /// Asks the Hub for the picks of the contest in `picks_for`.
    fn ask_picks(&mut self, ctx: &Context) {
        self.picks = Picks::Waiting;
        self.draft = None;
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

    /// Opens a file the contest has picked in the browser, which has the Hub's session.
    fn preview(&mut self, contest: &str, id: &str) {
        let Some(session) = vault::load() else {
            "Please sign in to the Hub first.".clone_into(&mut self.failure);
            return;
        };
        match contest_doc_url(HUB_URL, &session, contest, id) {
            Ok(url) => {
                let _ = open::that(url);
            }
            Err(error) => self.failure = error.to_string(),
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
        let contest = contest_of(state);
        let picked: &[String] = match &self.picks {
            Picks::Known(ids) => ids,
            _ => &[],
        };
        let mut preview = None;
        kit::group(ui, |ui| {
            for (at, doc) in docs.iter().enumerate() {
                if at > 0 {
                    kit::row_line(ui);
                }
                let sub = doc.description.as_deref().unwrap_or(&doc.filename);
                let open_with = contest
                    .as_deref()
                    .filter(|_| doc.can_preview() && picked.contains(&doc.id));
                let (_, ()) = ListRow::new(&doc.name, sub).show(ui, |ui| {
                    let (label, enabled) = match open_with {
                        Some(_) => ("Open in the browser", true),
                        None if doc.can_preview() => (
                            "Pick this file for the contest of the open profile to read it here",
                            false,
                        ),
                        None => ("Archives cannot be read in the browser", false),
                    };
                    let eye = ui
                        .add_enabled_ui(enabled, |ui| kit::icon_button(ui, Icon::Eye, label))
                        .inner;
                    if eye.clicked()
                        && let Some(contest) = open_with
                    {
                        preview = Some((contest.to_owned(), doc.id.clone()));
                    }
                    ui.add_space(8.0);
                    widgets::hint(ui, &format::bytes(doc.size));
                    ui.add_space(12.0);
                    let languages = if doc.languages.is_empty() {
                        "All".to_owned()
                    } else {
                        doc.languages.join(", ")
                    };
                    widgets::hint(ui, &languages);
                });
            }
        });
        if let Some((contest, id)) = preview {
            self.preview(&contest, &id);
        }
        widgets::hint(
            ui,
            "Pick which files go on a stick in the profile, on its Advanced tab.",
        );
    }

    /// The picker of the profile's Advanced tab: the Hub's files, ticked for the profile's contest.
    pub fn picker(&mut self, ui: &mut Ui, state: &AppState, ctx: &Context) {
        let contest = contest_of(state);
        let note = match (&self.picks, &self.draft) {
            (Picks::Known(ids), draft) => format!("{} picked", draft.as_ref().unwrap_or(ids).len()),
            _ => String::new(),
        };
        kit::section_label_note(ui, "Files from the Hub library", &note);
        kit::group(ui, |ui| {
            if let Some(why) = self.cannot_pick(state, contest.as_deref()) {
                row_text(ui, &why);
                return;
            }
            let Some(contest) = contest else { return };
            match &self.picks {
                Picks::Waiting => {
                    row_text(ui, "Asking the Hub\u{2026}");
                    return;
                }
                Picks::NotOnHub => {
                    row_text(
                        ui,
                        &format!(
                            "The Hub has no contest named \"{contest}\", so files cannot be picked for it."
                        ),
                    );
                    return;
                }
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
                    return;
                }
                Picks::Known(_) => {}
            }
            self.tick_list(ui, &contest, ctx);
        });
        if !self.save_failure.is_empty() {
            widgets::note(ui, Tone::Error, &self.save_failure);
        } else if !self.saved.is_empty() {
            widgets::note(ui, Tone::Ok, &self.saved);
        }
    }

    /// Why files cannot be picked now, in words, or none.
    fn cannot_pick(&self, state: &AppState, contest: Option<&str>) -> Option<String> {
        if state.hub_email.is_none() {
            return Some("Sign in to the Hub to pick files from its library.".to_owned());
        }
        if contest.is_none() {
            return Some(
                "Choose a contest on the Sticks to write page. Files are picked for a contest."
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

    fn tick_list(&mut self, ui: &mut Ui, contest: &str, ctx: &Context) {
        let Picks::Known(known) = &self.picks else {
            return;
        };
        let mut ids = self.draft.clone().unwrap_or_else(|| known.clone());
        let changed_from = known.clone();
        let Some(docs) = &self.docs else { return };
        let full = ids.len() >= MAX_DOC_PACKAGES;
        let mut toggled = None;
        for (at, doc) in docs.iter().enumerate() {
            if at > 0 {
                kit::row_line(ui);
            }
            let on = ids.contains(&doc.id);
            let sub = doc.description.as_deref().unwrap_or(&doc.filename);
            // A full list can only lose files.
            let (response, ()) = ListRow::new(&doc.name, sub)
                .pick(Pick::Box)
                .selected(on)
                .dim(full && !on)
                .show(ui, |ui| {
                    widgets::hint(ui, &format::bytes(doc.size));
                });
            if response.clicked() && (on || !full) {
                toggled = Some(doc.id.clone());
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
            if save.clicked()
                && let Some(ids) = self.draft.clone()
            {
                self.saving = true;
                self.save_failure.clear();
                let name = contest.to_owned();
                ask_hub(
                    ctx,
                    &self.sender,
                    {
                        let (name, ids) = (name.clone(), ids);
                        move |session| save_contest_picks(HUB_URL, session, &name, &ids)
                    },
                    move |answer| Event::Saved(name, answer),
                );
            }
            widgets::hint(
                ui,
                &format!("For the contest {contest}. The stick gets them when it is written."),
            );
        });
        ui.add_space(4.0);
    }
}

fn row_text(ui: &mut Ui, text: &str) {
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        widgets::hint(ui, text);
    });
    ui.add_space(6.0);
}
