//! Step 1, the base image: one from this PC, one downloaded from the Hub, or one built here
//! (`BaseImageStep.svelte` and `HubImagePicker.svelte` of the earlier window).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use ck_admin_core::{
    CreateOptions, CreateStep, HUB_URL, HubImage, HubImageStep, create_base_image, default_cache,
    download_hub_image, find_catalog_entry, import_image_cancellable, list_hub_images,
    prepare_hub_image_download, vault,
};
use eframe::egui::{Context, Role, Ui, WidgetInfo};

use crate::make::apps_picker::Picker;
use crate::make::format;
use crate::make::progress::Bar;
use crate::make::stick_job::Progress;
use crate::theme::tokens;
use crate::widgets::{self, Btn, Input, Tone};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Method {
    Hub,
    File,
    Build,
}

/// What a worker thread reports.
enum Event {
    /// The list, and the account generation it was asked in.
    Images(u64, Result<Vec<HubImage>, String>),
    Progress(Progress),
    /// A download or an import ended: where the new base image is, or why there is none.
    Finished(Result<PathBuf, String>),
}

pub struct Screen {
    /// How the admin is getting another image, once they asked to.
    pub(super) method: Option<Method>,
    /// The compressed download that was chosen, which is checked before it is used.
    pub(super) archive: Option<PathBuf>,
    sha256: String,
    /// The images the Hub offers, once asked.
    pub(super) hub: Option<Vec<HubImage>>,
    /// The place in `hub` of the chosen image; past the end while none is.
    pub(super) chosen: usize,
    loading: bool,
    /// Goes up when the account changes, so a list asked for another account is dropped.
    account: u64,
    /// A download or an import is running.
    importing: bool,
    /// Set to stop what is running; none while it cannot be stopped.
    cancel: Option<Arc<AtomicBool>>,
    /// Where what can be stopped writes its image.
    target: PathBuf,
    /// The apps to add when building here, and the Keeper OS patch to apply.
    picker: Picker,
    patch: Option<PathBuf>,
    bar: Bar,
    failure: String,
    /// An image that is to be the base from now on, until the page takes it.
    new_base: Option<PathBuf>,
    events: Receiver<Event>,
    sender: Sender<Event>,
}

impl Default for Screen {
    fn default() -> Self {
        let (sender, events) = channel();
        Self {
            method: None,
            archive: None,
            sha256: String::new(),
            hub: None,
            chosen: usize::MAX,
            loading: false,
            account: 0,
            importing: false,
            cancel: None,
            target: PathBuf::new(),
            picker: Picker::new(default_cache()),
            patch: None,
            bar: Bar::default(),
            failure: String::new(),
            new_base: None,
            events,
            sender,
        }
    }
}

/// Whether `text` can be a SHA-256: 64 hex digits.
fn is_sha256(text: &str) -> bool {
    let text = text.trim();
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether the chosen image is still there, looked at once a second: a file on a hung mount must not
/// stall every frame.
fn base_exists(ui: &Ui, base: &Path) -> bool {
    let id = ui.scope_id().with(("base-exists", base));
    let now = ui.input(|input| input.time);
    if let Some((at, found)) = ui.data(|data| data.get_temp::<(f64, bool)>(id))
        && now - at < 1.0
    {
        ui.ctx().request_repaint_after(Duration::from_secs(1));
        return found;
    }
    let found = base.is_file();
    ui.data_mut(|data| data.insert_temp(id, (now, found)));
    ui.ctx().request_repaint_after(Duration::from_secs(1));
    found
}

/// Where a new base image goes, asked with the system's dialog.
fn choose_base_to_save() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter("Disk image", &["img"])
        .set_file_name("keeper-os.img")
        .save_file()
}

/// Passes progress on four times a second at most, but always a new step and the end of one.
fn throttled(sender: Sender<Event>, ctx: Context) -> impl FnMut(&'static str, u64, u64) {
    let mut last = Instant::now();
    let mut previous = "";
    move |phase, done, total| {
        if phase == previous && done != total && last.elapsed() < Duration::from_millis(250) {
            return;
        }
        last = Instant::now();
        previous = phase;
        // The window may be gone by now; then nobody needs the answer.
        let _ = sender.send(Event::Progress(Progress {
            phase,
            done,
            total,
            checked: 0,
        }));
        ctx.request_repaint();
    }
}

impl Screen {
    pub fn failure(&self) -> &str {
        &self.failure
    }

    /// Whether a download or an import runs, which the other steps wait for.
    pub fn busy(&self) -> bool {
        self.importing
    }

    /// The image that was just chosen, downloaded, imported or built.
    pub fn take_new_base(&mut self) -> Option<PathBuf> {
        self.new_base.take()
    }

    /// The signed-in account changed: the images listed for one account are not for another.
    pub fn forget_account(&mut self) {
        self.account += 1;
        self.loading = false;
        self.hub = None;
        self.chosen = usize::MAX;
        self.failure.clear();
    }

    /// Takes what the worker threads reported.
    pub fn receive(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Images(account, _) if account != self.account => {}
                Event::Images(_, result) => {
                    self.loading = false;
                    match result {
                        Ok(mut images) => {
                            images.retain(|image| image.latest);
                            self.chosen = if images.len() == 1 { 0 } else { usize::MAX };
                            self.hub = Some(images);
                        }
                        Err(why) => self.failure = why,
                    }
                }
                Event::Progress(progress) => self.bar.update(progress, Instant::now()),
                Event::Finished(result) => {
                    self.importing = false;
                    self.bar.clear();
                    let cancelled = self
                        .cancel
                        .take()
                        .is_some_and(|cancel| cancel.load(Ordering::Relaxed));
                    match result {
                        Ok(out) => {
                            // An earlier failed try (a wrong hash) is over once one succeeds.
                            self.failure.clear();
                            self.adopt(out);
                        }
                        // The admin asked for this end, so it is no failure. An image that was
                        // saved all the same has a failure the admin must see.
                        Err(_) if cancelled && !self.target.exists() => self.failure.clear(),
                        Err(why) => self.failure = why,
                    }
                }
            }
        }
    }

    /// Makes `path` the base image and closes the choices.
    fn adopt(&mut self, path: PathBuf) {
        self.new_base = Some(path);
        self.archive = None;
        self.sha256.clear();
        self.method = None;
    }

    /// One button for both kinds of file: a raw image is used as it is, a download is checked and
    /// unpacked first.
    fn picked(&mut self, path: PathBuf) {
        self.failure.clear();
        let compressed = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("zst"));
        if compressed {
            self.archive = Some(path);
            self.sha256.clear();
        } else {
            self.adopt(path);
        }
    }

    pub fn show(&mut self, ui: &mut Ui, base: Option<&Path>, signed_in: bool, locked: bool) {
        if !tokens(ui.ctx()).classic() {
            self.show_modern(ui, base, signed_in, locked);
            return;
        }
        widgets::step_head(ui, 1, base.is_some(), "Base image", "");
        match base {
            Some(base) if self.method.is_none() => self.chosen_ui(ui, base, locked),
            _ => self.choices_ui(ui, base, signed_in, locked),
        }
        self.running_ui(ui);
    }

    /// The progress of what runs, and the way to stop it.
    fn running_ui(&mut self, ui: &mut Ui) {
        if !self.importing {
            return;
        }
        self.bar.show(ui);
        if let Some(cancel) = &self.cancel {
            let stopping = cancel.load(Ordering::Relaxed);
            let label = if stopping {
                "Cancelling\u{2026}"
            } else {
                "Cancel"
            };
            if Btn::new(label)
                .small()
                .enabled(!stopping)
                .show(ui)
                .clicked()
            {
                cancel.store(true, Ordering::Relaxed);
            }
        }
    }

    /// The page as the design has it: the image in use, then the ways to get another one.
    fn show_modern(&mut self, ui: &mut Ui, base: Option<&Path>, signed_in: bool, locked: bool) {
        widgets::card(ui, |ui| {
            widgets::title(ui, "Image in use");
            match base {
                Some(base) => {
                    let full = base.display().to_string();
                    let below = [full.as_str()];
                    widgets::path_row(ui, &format::file_name(base), &below, |ui| {
                        if base_exists(ui, base) {
                            widgets::pill(ui, Tone::Ok, "Ready");
                        } else {
                            widgets::pill(ui, Tone::Error, "File not found");
                        }
                    });
                }
                None => {
                    widgets::hint(ui, "No base image yet. Get one below.");
                }
            }
        });
        widgets::card(ui, |ui| {
            widgets::title(ui, "Or obtain another image");
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let ways = [
                    (Method::File, "Import file\u{2026}", true),
                    (Method::Hub, "Download from Hub", signed_in),
                    (Method::Build, "Create base image", true),
                ];
                for (method, label, possible) in ways {
                    let on = self.method == Some(method);
                    let button = Btn::new(label).enabled(!locked && possible);
                    let clicked = button.show(ui).clicked();
                    if clicked {
                        self.method = if on { None } else { Some(method) };
                    }
                }
            });
            if !signed_in {
                widgets::hint(ui, "Please sign in to the Hub to download an image.");
            }
            match self.method {
                Some(Method::Hub) => widgets::inner(ui, |ui| self.hub_ui(ui, signed_in, locked)),
                Some(Method::File) => widgets::inner(ui, |ui| self.file_ui(ui, locked)),
                Some(Method::Build) => widgets::inner(ui, |ui| self.build_ui(ui, locked)),
                None => {}
            }
        });
        self.running_ui(ui);
    }

    fn chosen_ui(&mut self, ui: &mut Ui, base: &Path, locked: bool) {
        let full = base.display().to_string();
        let below = [full.as_str()];
        widgets::path_row(ui, &format::file_name(base), &below, |ui| {
            let other = Btn::new("Use another image\u{2026}").small();
            if other.enabled(!locked).show(ui).clicked() {
                self.method = Some(Method::Hub);
            }
            // A file deleted or moved since it was chosen is not ready.
            if base_exists(ui, base) {
                widgets::pill(ui, Tone::Ok, "Ready");
            } else {
                widgets::pill(ui, Tone::Error, "File not found");
            }
        });
    }

    fn choices_ui(&mut self, ui: &mut Ui, base: Option<&Path>, signed_in: bool, locked: bool) {
        let hub_text = if signed_in {
            "The usual way."
        } else {
            "Please sign in to the Hub first."
        };
        let choices = [
            (Method::Hub, "Download from Keeper Hub", hub_text),
            (
                Method::File,
                "Use a file from this PC",
                "An image you already have.",
            ),
            (
                Method::Build,
                "Build one here",
                "Install Ubuntu in a virtual machine, with the apps you choose.",
            ),
        ];
        // Two equal columns, or one on a narrow window.
        let across = ui.available_width() + 10.0;
        let columns: u8 = if across >= 400.0 { 2 } else { 1 };
        let width = (across / f32::from(columns) - 10.0).floor();
        for line in choices.chunks(usize::from(columns)) {
            let height = line
                .iter()
                .map(|(_, name, text)| widgets::choice_height(ui, name, text, width))
                .fold(0.0, f32::max);
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                for &(method, name, text) in line {
                    let possible = !locked && (method != Method::Hub || signed_in);
                    ui.add_enabled_ui(possible, |ui| {
                        let on = self.method == Some(method);
                        if widgets::choice_sized(ui, on, name, text, width, height).clicked() {
                            self.method = Some(method);
                        }
                    });
                }
            });
        }
        match self.method {
            Some(Method::Hub) => widgets::inner(ui, |ui| self.hub_ui(ui, signed_in, locked)),
            Some(Method::File) => widgets::inner(ui, |ui| self.file_ui(ui, locked)),
            Some(Method::Build) => widgets::inner(ui, |ui| self.build_ui(ui, locked)),
            None => {}
        }
        if let Some(base) = base
            && self.method.is_some()
        {
            let keep = format!("Keep {}", format::file_name(base));
            let close = Btn::new("\u{d7}").small().enabled(!locked).show(ui);
            close.widget_info(|| WidgetInfo::labeled(Role::Button, true, keep.as_str()));
            if close.on_hover_text(&keep).clicked() {
                self.method = None;
            }
        }
    }

    fn file_ui(&mut self, ui: &mut Ui, locked: bool) {
        ui.horizontal(|ui| {
            widgets::hint(ui, "Please choose a disk image (.img or .img.zst).");
            widgets::info(
                ui,
                "A raw image (.img) or a Keeper Hub download (.img.zst), which is checked and unpacked.",
            );
        });
        let name = self
            .archive
            .as_deref()
            .map_or_else(|| "No file chosen".to_owned(), format::file_name);
        let full = self.archive.as_ref().map(|path| path.display().to_string());
        let below: Vec<&str> = full.iter().map(String::as_str).collect();
        let clicked = widgets::path_row(ui, &name, &below, |ui| {
            let button = Btn::new("Choose image file\u{2026}").small();
            button.enabled(!locked).show(ui).clicked()
        });
        if clicked
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("Keeper OS image or download", &["img", "zst"])
                .add_filter("Raw disk image", &["img"])
                .add_filter("Keeper OS download", &["zst"])
                .pick_file()
        {
            self.picked(path);
        }
        let Some(archive) = self.archive.clone() else {
            return;
        };
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = 4.0;
            let label = widgets::text(ui, "SHA-256 of this download").id;
            ui.add_enabled_ui(!locked, |ui| {
                let input = Input::new(&mut self.sha256).mono().show(ui);
                input.labelled_by(label);
            });
            widgets::hint(
                ui,
                "Copy the 64 characters shown next to this download on Keeper Hub.",
            );
        });
        let ready = !locked && is_sha256(&self.sha256);
        let button = Btn::new("Check and unpack\u{2026}").small();
        if button.enabled(ready).show(ui).clicked()
            && let Some(out) = choose_base_to_save()
        {
            self.import(archive, out, ui.ctx().clone());
        }
    }

    fn build_ui(&mut self, ui: &mut Ui, locked: bool) {
        self.picker.show(ui, locked);
        let name = self.patch.as_deref().map_or_else(
            || "No Keeper OS patch (a plain desktop)".to_owned(),
            format::file_name,
        );
        let full = self.patch.as_ref().map(|path| path.display().to_string());
        let below: Vec<&str> = full.iter().map(String::as_str).collect();
        let clicked = widgets::path_row(ui, &name, &below, |ui| {
            Btn::new("Choose Keeper OS patch\u{2026}")
                .small()
                .enabled(!locked)
                .show(ui)
                .clicked()
        });
        if clicked
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("Keeper OS patch", &["gz"])
                .pick_file()
        {
            self.patch = Some(path);
        }
        if self.patch.is_some()
            && Btn::new("Remove the patch")
                .small()
                .enabled(!locked)
                .show(ui)
                .clicked()
        {
            self.patch = None;
        }
        widgets::hint(
            ui,
            "Requires 30 GB of free space and takes 15 to 40 minutes.",
        );
        let button = Btn::new("Build the image\u{2026}").small();
        if button.enabled(!locked).show(ui).clicked()
            && let Some(out) = choose_base_to_save()
        {
            self.build(out, ui.ctx().clone());
        }
    }

    fn build(&mut self, out: PathBuf, ctx: Context) {
        self.start();
        let apps = self.picker.selected();
        let patch = self.patch.clone();
        let sender = self.sender.clone();
        thread::spawn(move || {
            let mut report = throttled(sender.clone(), ctx.clone());
            let result = find_catalog_entry("ubuntu-24.04")
                .and_then(|entry| {
                    create_base_image(
                        &CreateOptions {
                            entry,
                            out: out.clone(),
                            cache: default_cache(),
                            qemu_dir: None,
                            accel: if cfg!(windows) {
                                "whpx"
                            } else if cfg!(target_os = "macos") {
                                "hvf"
                            } else {
                                "kvm"
                            }
                            .to_owned(),
                            memory_mb: 4096,
                            timeout: Duration::from_mins(90),
                            patch,
                            apps,
                        },
                        |step, done, total| {
                            let phase = match step {
                                CreateStep::Download => "downloading",
                                CreateStep::Convert => "converting",
                                CreateStep::Provision => "installing",
                                CreateStep::Patch => "patching",
                                CreateStep::Hash => "checking",
                            };
                            report(phase, done, total);
                        },
                    )
                })
                .map(|_| out)
                .map_err(|e| e.to_string());
            let _ = sender.send(Event::Finished(result));
            ctx.request_repaint();
        });
    }

    fn hub_ui(&mut self, ui: &mut Ui, signed_in: bool, locked: bool) {
        if signed_in && self.hub.is_none() && !self.loading && self.failure.is_empty() {
            self.refresh(ui.ctx().clone());
        }
        let ready = !locked && !self.loading;
        let Some(images) = self.hub.as_ref().filter(|images| !images.is_empty()) else {
            let none = self.hub.is_some();
            if self.loading {
                widgets::skeleton(ui, &[(0.4, 14.0), (1.0, 30.0)]);
            } else {
                if Btn::new("Refresh")
                    .small()
                    .enabled(ready)
                    .show(ui)
                    .clicked()
                {
                    self.refresh(ui.ctx().clone());
                }
                if none {
                    widgets::hint(ui, "No images are available on the Hub.");
                }
            }
            return;
        };
        let labels: Vec<String> = images
            .iter()
            .map(|image| format!("{} {} ({})", image.name, image.version, image.profile))
            .collect();
        let mut options = vec![(usize::MAX, "Choose a version")];
        options.extend(labels.iter().map(String::as_str).enumerate());
        let chosen = &mut self.chosen;
        let mut download = None;
        let mut do_refresh = false;
        widgets::path_box(ui, |ui| {
            let id = images.get(*chosen).map(|image| image.id.clone());
            let about = images.get(*chosen).map(|image| {
                let size = format::bytes(image.size);
                match &image.filename {
                    Some(filename) => format!("{size} \u{b7} {filename}"),
                    None => size,
                }
            });
            widgets::strong(ui, "Image from Keeper Hub");
            // Only the selector shares the row, so the buttons centre on it, not on the title and hint.
            widgets::row(
                ui,
                |ui| {
                    ui.add_enabled_ui(ready, |ui| {
                        widgets::select(ui, "hub-image", chosen, &options);
                    });
                },
                |ui| {
                    let button = Btn::new("Download and verify\u{2026}").small();
                    if button.enabled(ready && id.is_some()).show(ui).clicked() {
                        download.clone_from(&id);
                    }
                    if Btn::new("Refresh")
                        .small()
                        .enabled(ready)
                        .show(ui)
                        .clicked()
                    {
                        do_refresh = true;
                    }
                },
            );
            if let Some(about) = &about {
                widgets::hint(ui, about);
            }
        });
        if do_refresh {
            self.refresh(ui.ctx().clone());
        }
        if let Some(id) = download
            && let Some(out) = choose_base_to_save()
        {
            self.download(id, out, ui.ctx().clone());
        }
    }

    fn refresh(&mut self, ctx: Context) {
        self.loading = true;
        self.failure.clear();
        let sender = self.sender.clone();
        let account = self.account;
        thread::spawn(move || {
            let result = vault::load()
                .ok_or_else(|| "Please sign in to the Hub first.".to_owned())
                .and_then(|session| {
                    vault::forget_ended(&session, list_hub_images(HUB_URL, &session))
                        .map_err(|e| e.to_string())
                });
            // The window may be gone by now; then nobody needs the answer.
            let _ = sender.send(Event::Images(account, result));
            ctx.request_repaint();
        });
    }

    /// Marks the running download or import as one that can be stopped.
    fn stoppable(&mut self, out: &Path) -> Arc<AtomicBool> {
        out.clone_into(&mut self.target);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = Some(Arc::clone(&cancel));
        cancel
    }

    fn start(&mut self) {
        self.importing = true;
        self.cancel = None;
        self.failure.clear();
        self.bar.clear();
    }

    fn download(&mut self, id: String, out: PathBuf, ctx: Context) {
        self.start();
        let cancel = self.stoppable(&out);
        let sender = self.sender.clone();
        thread::spawn(move || {
            let mut report = throttled(sender.clone(), ctx.clone());
            let result = vault::load()
                .ok_or_else(|| "Please sign in to the Hub first.".to_owned())
                .and_then(|session| {
                    let download = vault::forget_ended(
                        &session,
                        prepare_hub_image_download(HUB_URL, &session, &id),
                    )
                    .map_err(|e| e.to_string())?;
                    download_hub_image(download, &out, &cancel, |step, done, total| {
                        let phase = match step {
                            HubImageStep::Download => "downloading",
                            HubImageStep::Import => "importing",
                        };
                        report(phase, done, total);
                    })
                    .map_err(|e| e.to_string())
                });
            let _ = sender.send(Event::Finished(result.map(|()| out)));
            ctx.request_repaint();
        });
    }

    fn import(&mut self, archive: PathBuf, out: PathBuf, ctx: Context) {
        self.start();
        let cancel = self.stoppable(&out);
        let sha256 = self.sha256.trim().to_owned();
        let sender = self.sender.clone();
        thread::spawn(move || {
            let mut report = throttled(sender.clone(), ctx.clone());
            let result =
                import_image_cancellable(&archive, &out, &sha256, &cancel, |done, total| {
                    report("importing", done, total);
                })
                .map_err(|e| e.to_string());
            let _ = sender.send(Event::Finished(result.map(|()| out)));
            ctx.request_repaint();
        });
    }
}

#[cfg(test)]
impl Screen {
    pub(super) fn sample_pick(&mut self, path: PathBuf) {
        self.picked(path);
    }

    /// A download that is half done, for the pictures.
    pub(super) fn sample_download(&mut self) {
        self.method = Some(Method::Hub);
        self.start();
        let now = Instant::now();
        let mut progress = Progress {
            phase: "downloading",
            done: 0,
            total: 4_820_000_000,
            checked: 0,
        };
        let began = now.checked_sub(Duration::from_secs(20)).unwrap_or(now);
        self.bar.update(progress, began);
        progress.done = 1_900_000_000;
        self.bar.update(progress, now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Waits for the worker thread, which answers by itself.
    fn finish(screen: &mut Screen) {
        for _ in 0..200 {
            screen.receive();
            if !screen.busy() {
                break;
            }
            thread::sleep(Duration::from_millis(20));
        }
        assert!(!screen.busy());
    }

    #[test]
    fn the_hub_title_is_above_the_row_and_the_hint_below_it() {
        use egui_kittest::kittest::Queryable;
        let image: HubImage = serde_json::from_str(
            r#"{"id":"1","name":"keeper-os","version":"1.0","profile":"p","size":1024,"filename":"layout-check.img.zst","url":"https://example.invalid/i","sha256":""}"#,
        )
        .expect("image");
        let mut screen = Screen {
            hub: Some(vec![image]),
            chosen: 0,
            ..Screen::default()
        };
        let mut harness = egui_kittest::Harness::builder()
            .with_size([900.0, 400.0])
            .with_accessibility_check(false)
            .build_ui(|ui| {
                crate::theme::apply(ui.ctx(), crate::theme::Look::default());
                let semibold = crate::theme::font(crate::theme::Weight::Semibold, 1.0).family;
                if ui.fonts(|fonts| fonts.definitions().families.contains_key(&semibold)) {
                    screen.hub_ui(ui, true, false);
                }
            });
        harness.run_steps(4);
        let title = harness.get_by_label("Image from Keeper Hub").rect();
        let button = harness.get_by_label_contains("Download and verify").rect();
        let hint = harness.get_by_label_contains("layout-check.img.zst").rect();
        // A title or hint moved back into the row would stretch it and no longer sit above or below the button.
        assert!(
            title.max.y <= button.min.y,
            "title {title:?} button {button:?}"
        );
        assert!(
            hint.min.y >= button.max.y,
            "hint {hint:?} button {button:?}"
        );
    }

    #[test]
    fn a_raw_image_becomes_the_base_and_a_download_is_checked_first() {
        let mut screen = Screen {
            method: Some(Method::File),
            ..Screen::default()
        };
        screen.picked(PathBuf::from("keeper-os.IMG.ZST"));
        assert_eq!(screen.take_new_base(), None);
        assert!(screen.archive.is_some());
        screen.picked(PathBuf::from("keeper-os.img"));
        assert_eq!(screen.take_new_base(), Some(PathBuf::from("keeper-os.img")));
        assert!(screen.archive.is_none() && screen.method.is_none());
    }

    #[test]
    fn only_64_hex_digits_can_be_checked() {
        assert!(is_sha256(&format!(" {} ", "aF".repeat(32))));
        assert!(!is_sha256(&"a".repeat(63)));
        assert!(!is_sha256(&"g".repeat(64)));
    }

    #[test]
    fn a_finished_download_becomes_the_base_and_a_failed_one_does_not() {
        let mut screen = Screen::default();
        screen.start();
        let failed = Event::Finished(Err("no".to_owned()));
        assert!(screen.sender.send(failed).is_ok());
        screen.receive();
        assert_eq!(screen.take_new_base(), None);
        screen.start();
        let out = PathBuf::from("base.img");
        assert!(screen.sender.send(Event::Finished(Ok(out.clone()))).is_ok());
        screen.receive();
        assert_eq!(screen.take_new_base(), Some(out));
    }

    #[test]
    fn a_cancel_hides_the_failure_only_when_no_image_was_saved() {
        let saved = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
        for (out, shown) in [(PathBuf::from("never-saved.img"), ""), (saved, "no")] {
            let mut screen = Screen::default();
            screen.start();
            screen.stoppable(&out).store(true, Ordering::Relaxed);
            let failed = Event::Finished(Err("no".to_owned()));
            assert!(screen.sender.send(failed).is_ok());
            screen.receive();
            assert_eq!(screen.failure, shown);
        }
    }

    #[test]
    fn another_account_forgets_the_images_and_a_late_list_is_dropped() {
        let mut screen = Screen {
            hub: Some(Vec::new()),
            chosen: 0,
            ..Screen::default()
        };
        let late = Event::Images(screen.account, Ok(Vec::new()));
        screen.forget_account();
        assert!(screen.hub.is_none() && screen.chosen == usize::MAX);
        assert!(screen.sender.send(late).is_ok());
        screen.receive();
        assert!(screen.hub.is_none());
    }

    #[test]
    fn only_the_latest_hub_images_are_offered() {
        let entry = |id: &str, latest: Option<bool>| {
            let mut entry = serde_json::json!({
                "id": id, "name": "Keeper OS", "version": "1.0", "profile": "generic",
                "size": 1, "filename": null, "url": "", "sha256": ""
            });
            if let Some(latest) = latest {
                entry["latest"] = latest.into();
            }
            serde_json::from_value::<HubImage>(entry).expect("image")
        };
        let list = vec![
            entry("old", Some(false)),
            entry("new", Some(true)),
            entry("unmarked", None),
        ];
        let mut screen = Screen::default();
        let event = Event::Images(screen.account, Ok(list));
        assert!(screen.sender.send(event).is_ok());
        screen.receive();
        let offered = screen.hub.expect("list");
        let ids: Vec<&str> = offered.iter().map(|image| image.id.as_str()).collect();
        assert_eq!(ids, ["new", "unmarked"]);
    }

    #[test]
    fn importing_a_missing_download_reports_the_error_and_writes_nothing() {
        let dir = tempfile::tempdir().expect("folder");
        let out = dir.path().join("base.img");
        let mut screen = Screen {
            sha256: "00".repeat(32),
            ..Screen::default()
        };
        let archive = dir.path().join("missing.zst");
        screen.import(archive, out.clone(), Context::default());
        finish(&mut screen);
        assert_ne!(screen.failure, "");
        assert_eq!(screen.take_new_base(), None);
        assert!(!out.exists());
    }
}
