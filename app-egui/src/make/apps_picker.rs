//! The app search of "Build here": search Ubuntu's apps, see their icons and choose which to add
//! to the image. The standard contest apps are always there; this adds to them.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use ck_admin_core::{CatalogApp, load_app_catalog, valid_package};
use eframe::egui::{self, Context, Ui};

use crate::i18n::{tr, trf};
use crate::kit;
use crate::widgets::{self, Btn, Input};

/// Most rows drawn at once, so a search for "a" stays fast; the search box narrows it.
const SHOWN: usize = 60;

enum Event {
    Status(String),
    Loaded(Result<Vec<CatalogApp>, String>),
}

pub struct Picker {
    catalog: Option<Vec<CatalogApp>>,
    loading: bool,
    status: String,
    failure: String,
    search: String,
    only_selected: bool,
    /// Package names; they are checked again before they reach the install script.
    selected: BTreeSet<String>,
    typed: String,
    cache: PathBuf,
    events: Receiver<Event>,
    sender: Sender<Event>,
}

impl Picker {
    pub fn new(cache: PathBuf) -> Self {
        let (sender, events) = channel();
        Self {
            catalog: None,
            loading: false,
            status: String::new(),
            failure: String::new(),
            search: String::new(),
            only_selected: false,
            selected: BTreeSet::new(),
            typed: String::new(),
            cache,
            events,
            sender,
        }
    }

    /// A loaded catalog with some apps chosen, for the pictures of the window.
    #[cfg(test)]
    pub fn sample(&mut self, apps: &[(&str, &str, &str)], chosen: &[&str]) {
        self.catalog = Some(
            apps.iter()
                .map(|(package, name, summary)| CatalogApp {
                    package: (*package).to_owned(),
                    name: (*name).to_owned(),
                    summary: (*summary).to_owned(),
                    icon: None,
                })
                .collect(),
        );
        self.selected = chosen.iter().map(|package| (*package).to_owned()).collect();
    }

    pub fn selected(&self) -> Vec<String> {
        self.selected.iter().cloned().collect()
    }

    fn load(&mut self, ctx: &Context) {
        self.loading = true;
        self.failure.clear();
        let (sender, ctx, cache) = (self.sender.clone(), ctx.clone(), self.cache.clone());
        thread::spawn(move || {
            let report = sender.clone();
            let result = load_app_catalog(&cache, |text| {
                let _ = report.send(Event::Status(text.to_owned()));
            })
            .map_err(|e| e.to_string());
            // The window may be gone by now; then nobody needs the answer.
            let _ = sender.send(Event::Loaded(result));
            ctx.request_repaint();
        });
    }

    fn receive(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Status(text) => self.status = text,
                Event::Loaded(result) => {
                    self.loading = false;
                    match result {
                        Ok(apps) => self.catalog = Some(apps),
                        Err(why) => self.failure = why,
                    }
                }
            }
        }
    }

    pub fn show(&mut self, ui: &mut Ui, locked: bool) {
        self.receive();
        if self.catalog.is_none() && !self.loading && self.failure.is_empty() {
            self.load(ui.ctx());
        }
        kit::section_label(ui, tr("apps.title"));
        if self.loading {
            if !self.status.is_empty() {
                widgets::hint(ui, &format!("{}\u{2026}", self.status));
            }
            widgets::skeleton(
                ui,
                &[
                    (1.0, 28.0),
                    (1.0, 28.0),
                    (0.9, 28.0),
                    (1.0, 28.0),
                    (0.8, 28.0),
                ],
            );
            return;
        }
        if !self.failure.is_empty() {
            widgets::note(ui, widgets::Tone::Error, &self.failure.clone());
            if Btn::new(tr("common.retry")).small().show(ui).clicked() {
                self.failure.clear();
            }
            return;
        }
        // The boxes leave room for the control beside them, so it never leaves the window.
        let room = ui.available_width();
        ui.horizontal(|ui| {
            Input::new(&mut self.search)
                .placeholder(tr("apps.search"))
                .width((room - 190.0).max(120.0))
                .show(ui);
            let selected = trf("apps.selected", &[("count", &self.selected.len())]);
            kit::segmented(
                ui,
                &mut self.only_selected,
                &[(false, tr("apps.all")), (true, selected.as_str())],
            );
        });
        self.list(ui, locked);
        ui.horizontal(|ui| {
            let invalid = !self.typed.is_empty() && !valid_package(self.typed.trim());
            Input::new(&mut self.typed)
                .placeholder(tr("apps.type_package"))
                .invalid(invalid)
                .width((room - 140.0).max(120.0))
                .show(ui);
            let name = self.typed.trim().to_owned();
            if Btn::new(tr("apps.add_package"))
                .small()
                .enabled(!locked && valid_package(&name))
                .show(ui)
                .clicked()
            {
                self.selected.insert(name);
                self.typed.clear();
            }
        });
    }

    fn list(&mut self, ui: &mut Ui, locked: bool) {
        let needle = self.search.trim().to_lowercase();
        let rows: Vec<CatalogApp> = self
            .catalog
            .iter()
            .flatten()
            .filter(|a| !self.only_selected || self.selected.contains(&a.package))
            .filter(|a| {
                needle.is_empty()
                    || a.name.to_lowercase().contains(&needle)
                    || a.package.contains(&needle)
                    || a.summary.to_lowercase().contains(&needle)
            })
            .take(SHOWN)
            .cloned()
            .collect();
        // Packages typed by name are not in the catalog; show them when only the chosen are shown.
        let extra: Vec<String> = if self.only_selected {
            let known: BTreeSet<&str> = rows.iter().map(|a| a.package.as_str()).collect();
            self.selected
                .iter()
                .filter(|p| !known.contains(p.as_str()))
                .filter(|p| needle.is_empty() || p.contains(&needle))
                .cloned()
                .collect()
        } else {
            Vec::new()
        };
        if rows.is_empty() && extra.is_empty() {
            widgets::hint(ui, tr("apps.none_found"));
        }
        let mut toggled = None;
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .id_salt("app-picker")
            .show(ui, |ui| {
                kit::group(ui, |ui| {
                    let mut first = true;
                    for app in &rows {
                        if !first {
                            kit::row_line(ui);
                        }
                        first = false;
                        let chosen = self.selected.contains(&app.package);
                        let row = kit::ListRow::new(&app.name, &app.summary)
                            .pick(kit::Pick::Box)
                            .selected(chosen)
                            .dim(locked);
                        let (response, ()) = row.show(ui, |_| {});
                        if response.clicked() && !locked {
                            toggled = Some(app.package.clone());
                        }
                    }
                    for package in &extra {
                        if !first {
                            kit::row_line(ui);
                        }
                        first = false;
                        let row = kit::ListRow::new(package, tr("apps.typed_package"))
                            .pick(kit::Pick::Box)
                            .selected(true)
                            .dim(locked);
                        let (response, ()) = row.show(ui, |_| {});
                        if response.clicked() && !locked {
                            toggled = Some(package.clone());
                        }
                    }
                });
            });
        if let Some(package) = toggled
            && !self.selected.remove(&package)
        {
            self.selected.insert(package);
        }
    }
}
