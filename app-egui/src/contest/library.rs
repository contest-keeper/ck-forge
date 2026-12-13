//! The page "Files": what the Hub's library offers for sticks, read from the Hub.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use ck_admin_core::{HUB_URL, LibraryDoc, list_library, vault};
use eframe::egui::{Context, Ui};

use crate::kit::{self, ListRow};
use crate::make::format;
use crate::state::AppState;
use crate::widgets::{self, Tone};

pub struct Library {
    docs: Option<Vec<LibraryDoc>>,
    loading: bool,
    failure: String,
    /// The account the list was asked for; another account asks again.
    asked_for: Option<String>,
    events: Receiver<Result<Vec<LibraryDoc>, String>>,
    sender: Sender<Result<Vec<LibraryDoc>, String>>,
}

impl Default for Library {
    fn default() -> Self {
        let (sender, events) = channel();
        Self {
            docs: None,
            loading: false,
            failure: String::new(),
            asked_for: None,
            events,
            sender,
        }
    }
}

impl Library {
    pub fn count(&self) -> Option<usize> {
        self.docs.as_ref().map(Vec::len).filter(|count| *count > 0)
    }

    /// Takes the Hub's answer, and forgets the list when the account changes.
    pub fn poll(&mut self, ctx: &Context, state: &AppState) {
        while let Ok(answer) = self.events.try_recv() {
            self.loading = false;
            match answer {
                Ok(docs) => {
                    self.failure.clear();
                    self.docs = Some(docs);
                }
                Err(why) => self.failure = why,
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
    }

    pub fn refresh(&mut self, ctx: &Context) {
        if self.loading {
            return;
        }
        self.loading = true;
        let (sender, ctx) = (self.sender.clone(), ctx.clone());
        thread::spawn(move || {
            let answer = vault::load()
                .ok_or_else(|| "Please sign in to the Hub first.".to_owned())
                .and_then(|session| {
                    vault::forget_ended(&session, list_library(HUB_URL, &session))
                        .map_err(|error| error.to_string())
                });
            // The window may be gone by now; then nobody needs the answer.
            let _ = sender.send(answer);
            ctx.request_repaint();
        });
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
        kit::group(ui, |ui| {
            for (at, doc) in docs.iter().enumerate() {
                if at > 0 {
                    kit::row_line(ui);
                }
                let sub = doc.filename.clone();
                let (_, ()) = ListRow::new(&doc.name, &sub).show(ui, |ui| {
                    widgets::hint(ui, &format::bytes(doc.size));
                    if !doc.languages.is_empty() {
                        ui.add_space(12.0);
                        widgets::hint(ui, &doc.languages.join(", "));
                    }
                });
            }
        });
        widgets::hint(
            ui,
            "The files that go on a stick are chosen for each contest on the Hub.",
        );
    }
}
