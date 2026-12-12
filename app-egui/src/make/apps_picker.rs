//! The app search of "Build here": search Ubuntu's apps, see their icons and choose which to add
//! to the image. The standard contest apps are always there; this adds to them.

use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;

use ck_admin_core::{CatalogApp, icons_dir, load_app_catalog, valid_package};
use eframe::egui::{self, Context, TextureHandle, Ui};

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
    textures: HashMap<String, Option<TextureHandle>>,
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
            textures: HashMap::new(),
            cache,
            events,
            sender,
        }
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

    fn icon(&mut self, ctx: &Context, app: &CatalogApp) -> Option<TextureHandle> {
        let file = app.icon.as_ref()?;
        self.textures
            .entry(file.clone())
            .or_insert_with(|| {
                let bytes = std::fs::read(icons_dir(&self.cache).join(file)).ok()?;
                let picture = image::load_from_memory(&bytes).ok()?.to_rgba8();
                let size = [picture.width() as usize, picture.height() as usize];
                let color = egui::ColorImage::from_rgba_unmultiplied(size, picture.as_raw());
                Some(ctx.load_texture(file, color, egui::TextureOptions::LINEAR))
            })
            .clone()
    }

    pub fn show(&mut self, ui: &mut Ui, locked: bool) {
        self.receive();
        if self.catalog.is_none() && !self.loading && self.failure.is_empty() {
            self.load(ui.ctx());
        }
        widgets::hint(
            ui,
            "Added to the standard apps. Such an image is for your own use, not for publishing.",
        );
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
            if Btn::new("Try again").small().show(ui).clicked() {
                self.failure.clear();
            }
            return;
        }
        // The boxes leave room for the control beside them, so it never leaves the window.
        let room = ui.available_width();
        ui.horizontal(|ui| {
            Input::new(&mut self.search)
                .placeholder("Search apps, for example editor, python, ide")
                .width((room - 190.0).max(120.0))
                .show(ui);
            let label = format!("Selected ({})", self.selected.len());
            widgets::check(ui, &mut self.only_selected, &label);
        });
        ui.horizontal(|ui| {
            let invalid = !self.typed.is_empty() && !valid_package(self.typed.trim());
            Input::new(&mut self.typed)
                .placeholder("Or type an exact package name, for example htop")
                .invalid(invalid)
                .width((room - 140.0).max(120.0))
                .show(ui);
            let name = self.typed.trim().to_owned();
            if Btn::new("Add package")
                .small()
                .enabled(!locked && valid_package(&name))
                .show(ui)
                .clicked()
            {
                self.selected.insert(name);
                self.typed.clear();
            }
        });
        self.list(ui, locked);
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
            widgets::hint(ui, "No matching apps were found.");
        }
        egui::ScrollArea::vertical()
            .max_height(320.0)
            .id_salt("app-picker")
            .show(ui, |ui| {
                for app in &rows {
                    let texture = self.icon(ui.ctx(), app);
                    let chosen = self.selected.contains(&app.package);
                    let clicked = widgets::card(ui, |ui| {
                        ui.horizontal(|ui| {
                            match &texture {
                                Some(t) => ui.add(
                                    egui::Image::new(t).fit_to_exact_size(egui::vec2(32.0, 32.0)),
                                ),
                                None => ui.allocate_response(
                                    egui::vec2(32.0, 32.0),
                                    egui::Sense::hover(),
                                ),
                            };
                            ui.vertical(|ui| {
                                widgets::strong(ui, &app.name);
                                widgets::hint(ui, &app.summary);
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let mut on = chosen;
                                ui.add_enabled_ui(!locked, |ui| widgets::check(ui, &mut on, "Add"))
                                    .inner
                                    .changed()
                            })
                            .inner
                        })
                        .inner
                    });
                    if clicked {
                        if chosen {
                            self.selected.remove(&app.package);
                        } else {
                            self.selected.insert(app.package.clone());
                        }
                    }
                }
                for package in extra {
                    ui.horizontal(|ui| {
                        widgets::strong(ui, &package);
                        if Btn::new("Remove")
                            .small()
                            .enabled(!locked)
                            .show(ui)
                            .clicked()
                        {
                            self.selected.remove(&package);
                        }
                    });
                }
            });
    }
}
