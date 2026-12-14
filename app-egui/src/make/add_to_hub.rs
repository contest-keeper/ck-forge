//! The page "Add sticks to Hub": the sticks in Forge's registry files, marked by whether the Hub
//! has them. A stick written while signed out, or while the Hub could not be reached, is added here.
//!
//! The registry files hold the sticks' secrets. Only ids and labels are kept here, and a file is
//! sent by the same call that registers sticks during a write.

use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use ck_admin_core::{HUB_URL, Pushed, Registry, folder_of, push_registry_signed_in};
use eframe::egui::{Context, Ui};

use crate::kit;
use crate::make::sticks::{hub_error, list_sticks_on_hub, saved_session};
use crate::widgets::{self, Btn, Tone};

const REGISTRY: &str = "ck-registry.json";

/// A stick of a registry file, without its secret.
struct Local {
    id: String,
    name: String,
    file: PathBuf,
}

/// The sticks of all registry files, and why a file could not be read.
#[derive(Default)]
struct Found {
    sticks: Vec<Local>,
    broken: Vec<String>,
}

/// What came of sending the registry files.
#[derive(Default)]
struct Sent {
    ids: Vec<String>,
    added: u64,
    conflicts: Vec<String>,
    /// Why a file was not sent. The files before it were.
    failure: Option<String>,
}

/// What a worker thread reports, with the generation it was asked in.
enum Event {
    /// The ids of the sticks the Hub has.
    Known(u64, Result<BTreeSet<String>, String>),
    Added(u64, Sent),
}

type Known = fn() -> Result<BTreeSet<String>, String>;
type Push = fn(&str, &Path) -> Result<Pushed, String>;

fn known_on_hub() -> Result<BTreeSet<String>, String> {
    Ok(list_sticks_on_hub()?
        .into_iter()
        .map(|stick| stick.stick_id)
        .collect())
}

fn push(email: &str, registry: &Path) -> Result<Pushed, String> {
    let session = saved_session()?;
    // The sticks must only reach the organization of the account the page names.
    if session.email != email {
        return Err("another account is signed in now".to_owned());
    }
    ck_admin_core::vault::forget_ended(
        &session,
        push_registry_signed_in(HUB_URL, &session, registry),
    )
    .map_err(hub_error)
}

/// The registry files Forge knows of: in its folder, in the folders of the profiles saved there,
/// and beside the open profile. Also says when the profile folders could not all be listed, so a
/// missing stick is not taken for one that was never written.
fn registries(data: Option<&Path>, profile: Option<&Path>) -> (BTreeSet<PathBuf>, Option<String>) {
    let mut folders = Vec::new();
    let mut failure = None;
    if let Some(data) = data {
        folders.push(data.to_owned());
        let profiles = data.join("profiles");
        let why = format!(
            "Forge could not read all profile folders in {}. Some sticks may be missing from this list.",
            profiles.display()
        );
        match std::fs::read_dir(&profiles) {
            Ok(entries) => {
                for entry in entries {
                    match entry {
                        Ok(entry) => folders.push(entry.path()),
                        Err(_) => failure = Some(why.clone()),
                    }
                }
            }
            // No profile has been saved in the Forge folder yet.
            Err(e) if e.kind() == ErrorKind::NotFound => {}
            Err(_) => failure = Some(why),
        }
    }
    folders.extend(profile.map(|profile| folder_of(profile).to_owned()));
    let files = folders
        .into_iter()
        .map(|folder| folder.join(REGISTRY))
        .filter(|file| may_be_registry(file))
        .collect();
    (files, failure)
}

/// Whether `file` is there to be read. A file that cannot even be asked about is kept, so that
/// reading it fails and is reported instead of its sticks going missing silently.
fn may_be_registry(file: &Path) -> bool {
    match std::fs::metadata(file) {
        Ok(found) => found.is_file(),
        // Not there, or beside a stray file in the profiles folder.
        Err(e) => !matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory),
    }
}

/// The sticks of this computer, and everything that could not be read.
fn scan(data: Option<&Path>, profile: Option<&Path>) -> Found {
    let (files, failure) = registries(data, profile);
    let mut found = read(&files);
    found.broken.extend(failure);
    found
}

/// The sticks of the registry files, each once. The reason of a broken file is left out: it can
/// quote a secret.
fn read(files: &BTreeSet<PathBuf>) -> Found {
    let mut found = Found::default();
    let mut seen = BTreeSet::new();
    for file in files {
        let Ok(registry) = Registry::load(file) else {
            found.broken.push(format!(
                "Forge could not read the registry file {}.",
                file.display()
            ));
            continue;
        };
        for entry in registry.list() {
            let id = entry.stick_id.to_string();
            if !seen.insert(id.clone()) {
                continue;
            }
            let mut name = entry.contest.clone();
            if let Some(number) = entry.machine_number {
                name = format!("{name} \u{b7} machine {number}");
            }
            if !entry.team.is_empty() {
                name = format!("{name} \u{b7} {}", entry.team);
            }
            found.sticks.push(Local {
                id,
                name,
                file: file.clone(),
            });
        }
    }
    found
}

/// An error of the Hub as a sentence of its own.
fn sentence(why: &str) -> String {
    let mut letters = why.trim().trim_end_matches('.').chars();
    let first = letters.next().map(|c| c.to_ascii_uppercase());
    format!("{}.", first.into_iter().chain(letters).collect::<String>())
}

pub struct Screen {
    /// The sticks of this computer, read when the page is opened.
    local: Option<Found>,
    /// The ids the Hub has, once it answered.
    known: Option<BTreeSet<String>>,
    asking: bool,
    adding: bool,
    /// Goes up when the page, the account or the files change, so a late answer is dropped.
    generation: u64,
    failure: String,
    success: String,
    /// How the Hub is asked and told; tests never reach the credential vault or the Hub.
    ask: Known,
    send: Push,
    events: Receiver<Event>,
    sender: Sender<Event>,
}

impl Default for Screen {
    fn default() -> Self {
        let (sender, events) = channel();
        Self {
            local: None,
            known: None,
            asking: false,
            adding: false,
            generation: 0,
            failure: String::new(),
            success: String::new(),
            ask: known_on_hub,
            send: push,
            events,
            sender,
        }
    }
}

impl Screen {
    pub fn adding(&self) -> bool {
        self.adding
    }

    /// The files and the Hub may no longer be as they were: both are read again.
    pub fn forget(&mut self) {
        self.generation += 1;
        self.local = None;
        self.known = None;
        self.asking = false;
        self.failure.clear();
        self.success.clear();
    }

    pub fn receive(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Known(generation, result) if generation == self.generation => {
                    self.asking = false;
                    match result {
                        Ok(ids) => self.known = Some(ids),
                        Err(why) => {
                            self.failure = format!(
                                "Forge could not check which sticks the Hub has. {}",
                                sentence(&why)
                            );
                        }
                    }
                }
                Event::Added(generation, sent) => {
                    // The thread has ended, whichever account its answer is for.
                    self.adding = false;
                    if generation == self.generation {
                        self.added(sent);
                    }
                }
                Event::Known(..) => {}
            }
        }
    }

    fn added(&mut self, sent: Sent) {
        if !sent.ids.is_empty() {
            let known = self.known.get_or_insert_default();
            known.extend(
                sent.ids
                    .into_iter()
                    .filter(|id| !sent.conflicts.contains(id)),
            );
        }
        if sent.added > 0 {
            let word = if sent.added == 1 { "stick" } else { "sticks" };
            self.success = format!("The Hub added {} {word}.", sent.added);
        }
        // Whatever was not sent stays marked, for another try.
        if let Some(why) = sent.failure {
            self.failure = format!(
                "Some sticks were not added to the Hub. {} Please try again.",
                sentence(&why)
            );
        } else if !sent.conflicts.is_empty() {
            self.failure = format!(
                "The Hub refused these sticks, because it already holds their IDs with another key or for another organization: {}. Please check that you are signed in with the correct account.",
                sent.conflicts.join(", ")
            );
        } else if sent.added == 0 {
            "The Hub already had these sticks.".clone_into(&mut self.success);
        }
    }

    fn check(&mut self, ctx: Context) {
        self.asking = true;
        self.failure.clear();
        let (ask, sender, generation) = (self.ask, self.sender.clone(), self.generation);
        thread::spawn(move || {
            // The window may be gone by now; then nobody needs the answer.
            let _ = sender.send(Event::Known(generation, ask()));
            ctx.request_repaint();
        });
    }

    /// The files that hold a stick the Hub does not have.
    fn files_to_send(&self) -> BTreeSet<PathBuf> {
        self.missing()
            .iter()
            .map(|stick| stick.file.clone())
            .collect()
    }

    fn add(&mut self, email: String, ctx: Context) {
        self.adding = true;
        self.failure.clear();
        self.success.clear();
        let files = self.files_to_send();
        let (send, sender, generation) = (self.send, self.sender.clone(), self.generation);
        thread::spawn(move || {
            let mut outcome = Sent::default();
            for file in files {
                let ids = read(&BTreeSet::from([file.clone()])).sticks;
                match send(&email, &file) {
                    Ok(pushed) => {
                        outcome.ids.extend(ids.into_iter().map(|stick| stick.id));
                        outcome.added += pushed.added as u64;
                        outcome.conflicts.extend(pushed.conflicts);
                    }
                    Err(why) => outcome.failure = Some(why),
                }
            }
            // The window may be gone by now; then nobody needs the answer.
            let _ = sender.send(Event::Added(generation, outcome));
            ctx.request_repaint();
        });
    }

    /// The sticks the Hub is not known to have: all of them until it answered.
    fn missing(&self) -> Vec<&Local> {
        let Some(found) = &self.local else {
            return Vec::new();
        };
        found
            .sticks
            .iter()
            .filter(|stick| {
                self.known
                    .as_ref()
                    .is_none_or(|ids| !ids.contains(&stick.id))
            })
            .collect()
    }

    /// The sticks written on this computer, each marked with whether the Hub has it.
    fn written_list(&self, ui: &mut Ui) {
        kit::group(ui, |ui| {
            let Some(found) = &self.local else {
                return;
            };
            if found.sticks.is_empty() {
                // "Check again" stays below, so a fixed registry can be read again.
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    widgets::hint(ui, "No written sticks were found on this computer.");
                });
                ui.add_space(6.0);
            }
            for (at, stick) in found.sticks.iter().enumerate() {
                if at > 0 {
                    kit::row_line(ui);
                }
                let (_, ()) = kit::ListRow::new(&stick.name, &stick.id)
                    .icon(kit::Icon::Usb)
                    .show(ui, |ui| {
                        if let Some(known) = &self.known {
                            if known.contains(&stick.id) {
                                widgets::pill(ui, Tone::Ok, "On the Hub");
                            } else {
                                widgets::pill(ui, Tone::Info, "Not on the Hub");
                            }
                        }
                    });
            }
        });
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        data: Option<&Path>,
        profile: Option<&Path>,
        email: Option<&str>,
        locked: bool,
    ) {
        if self.local.is_none() {
            self.local = Some(scan(data, profile));
        }
        let empty = self.local.as_ref().is_none_or(|f| f.sticks.is_empty());
        if !empty
            && email.is_some()
            && self.known.is_none()
            && !self.asking
            // A check started during a submission could return after it and overwrite the ids it recorded.
            && !self.adding
            && self.failure.is_empty()
        {
            self.check(ui.ctx().clone());
        }
        let idle = !locked && !self.asking && !self.adding;
        let (mut add, mut again) = (false, false);
        match email {
            None => widgets::note(
                ui,
                Tone::Warn,
                "Please sign in to the Hub (bottom left) to check these sticks and add them.",
            ),
            Some(email) => {
                widgets::hint(
                    ui,
                    &format!("Sticks are added to the organization of {email}."),
                );
            }
        }
        if self.asking {
            widgets::hint(ui, "Forge is checking which sticks the Hub already has.");
        }
        if !self.failure.is_empty() {
            widgets::note(ui, Tone::Error, &self.failure);
        }
        if !self.success.is_empty() {
            widgets::note(ui, Tone::Ok, &self.success);
        }
        if let Some(found) = &self.local {
            for why in &found.broken {
                widgets::note(ui, Tone::Error, why);
            }
        }
        kit::section_label(ui, "Sticks written on this computer");
        self.written_list(ui);
        widgets::hint(
            ui,
            "A stick written while signed out reports once it has been added. One written that way by an earlier Keeper Forge has no Hub address: please write it again.",
        );
        let waiting = self.missing().len();
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let ready = idle && email.is_some() && waiting > 0;
            let label = if self.adding {
                "Adding\u{2026}".to_owned()
            } else {
                format!("Add {waiting} to Hub")
            };
            add = Btn::new(&label)
                .small()
                .primary()
                .enabled(ready)
                .show(ui)
                .clicked();
            again = Btn::new("Check again")
                .small()
                .enabled(idle)
                .show(ui)
                .clicked();
            if waiting > 0 && email.is_some() {
                let noun = if waiting == 1 {
                    "stick is"
                } else {
                    "sticks are"
                };
                widgets::hint(ui, &format!("{waiting} {noun} not on the Hub yet."));
            }
        });
        if add && let Some(email) = email {
            self.add(email.to_owned(), ui.ctx().clone());
        } else if again {
            self.forget();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    fn wait(screen: &mut Screen) {
        let event = screen
            .events
            .recv_timeout(Duration::from_secs(10))
            .expect("an answer");
        screen.sender.send(event).expect("the screen listens");
        screen.receive();
    }

    fn ids(screen: &Screen) -> Vec<&str> {
        screen
            .missing()
            .iter()
            .map(|stick| stick.id.as_str())
            .collect()
    }

    fn write(file: &Path, ids: &[&str]) {
        let entries: Vec<String> = ids
            .iter()
            .map(|id| {
                format!(
                    r#"{{"stick_id":"{id}","token":"0123456789abcdef","team":"","site":"","contest":"C","image":"","created_at":"2026-11-19T11:08:13"}}"#
                )
            })
            .collect();
        std::fs::create_dir_all(file.parent().expect("folder")).expect("folder");
        std::fs::write(file, format!(r#"{{"sticks":[{}]}}"#, entries.join(","))).expect("registry");
    }

    #[test]
    fn a_stick_of_any_profile_stays_marked_until_the_hub_has_it() {
        let data = tempfile::tempdir().expect("temp folder");
        write(&data.path().join(REGISTRY), &["there", "new"]);
        write(
            &data.path().join("profiles/other").join(REGISTRY),
            &["taken"],
        );

        let mut screen = Screen {
            ask: || Ok(BTreeSet::from(["there".to_owned()])),
            send: |_, _| Err("cannot reach the Hub".to_owned()),
            ..Screen::default()
        };
        screen.local = Some(scan(Some(data.path()), None));
        screen.check(Context::default());
        wait(&mut screen);
        assert_eq!(ids(&screen), ["new", "taken"]);

        let email = "a@example.org".to_owned();
        screen.add(email.clone(), Context::default());
        wait(&mut screen);
        assert_eq!(ids(&screen), ["new", "taken"]);
        assert!(
            screen
                .failure
                .contains("Cannot reach the Hub. Please try again.")
        );

        screen.send = |_, _| {
            Ok(Pushed {
                added: 1,
                already_known: 0,
                conflicts: vec!["taken".to_owned()],
            })
        };
        screen.add(email, Context::default());
        wait(&mut screen);
        assert_eq!(ids(&screen), ["taken"]);
        assert!(screen.failure.contains("taken"));
    }

    #[test]
    #[ignore = "pictures of the page, see shots.rs"]
    fn shots_of_add() {
        crate::shots::capture("add-to-hub", 0.0, |forge| {
            crate::shots::signed_in(forge, "");
            forge.step = crate::app::ADD;
            forge.make.email.clone_from(&forge.state.hub_email);
            forge.make.write.email.clone_from(&forge.state.hub_email);
            let stick = |id: &str, name: &str| Local {
                id: id.to_owned(),
                name: name.to_owned(),
                file: PathBuf::new(),
            };
            let there = "5545afb7-cf39-4d03-9c99-2b47345764c8";
            forge.make.add.local = Some(Found {
                sticks: vec![
                    stick(there, "ONI 2026 \u{b7} machine 1"),
                    stick(
                        "9c99afb7-cf39-4d03-9c99-2b47345764c8",
                        "ONI 2026 \u{b7} machine 2",
                    ),
                ],
                broken: Vec::new(),
            });
            forge.make.add.known = Some(BTreeSet::from([there.to_owned()]));
        });
    }

    #[test]
    fn profile_folders_that_cannot_be_listed_are_reported() {
        let data = tempfile::tempdir().expect("temp folder");
        std::fs::create_dir_all(data.path().join("profiles/empty")).expect("folder");
        std::fs::write(data.path().join("profiles/.DS_Store"), "").expect("stray file");
        assert_eq!(scan(Some(data.path()), None).broken.len(), 0);
        std::fs::remove_dir_all(data.path().join("profiles")).expect("removed");
        // A file where the folder belongs cannot be listed.
        std::fs::write(data.path().join("profiles"), "").expect("file");
        assert_eq!(scan(Some(data.path()), None).broken.len(), 1);
    }

    #[test]
    fn a_broken_registry_file_is_reported_without_quoting_it() {
        let folder = tempfile::tempdir().expect("temp folder");
        let file = folder.path().join(REGISTRY);
        std::fs::write(&file, r#"{"sticks":"0123456789abcdef"}"#).expect("registry");
        let found = read(&BTreeSet::from([file]));
        assert_eq!(found.broken.len(), 1);
        assert!(!found.broken[0].contains("0123456789abcdef"));
    }
}
