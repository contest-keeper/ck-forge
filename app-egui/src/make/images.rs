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
use eframe::egui::{Align, Context, Id, Layout, Ui};

use crate::kit;
use crate::make::apps_picker::Picker;
use crate::make::format;
use crate::make::progress::Bar;
use crate::make::stick_job::Progress;
use crate::widgets::{self, Btn, Tone};

/// What a worker thread reports.
enum Event {
    /// The list, and the account generation it was asked in.
    Images(u64, Result<Vec<HubImage>, String>),
    Progress(Progress),
    /// A download or an import ended: where the new base image is, or why there is none.
    Finished(Result<PathBuf, String>),
}

// Independent flags of the page, not states of one thing.
#[allow(clippy::struct_excessive_bools)]
pub struct Screen {
    /// The panel to build an image here is open.
    pub(super) building: bool,
    /// The image file the admin asked to delete, until they answer.
    deleting: Option<PathBuf>,
    /// An image file that was deleted, until the page takes it.
    forgotten: Option<PathBuf>,
    /// Whether the older images of the Hub are listed.
    show_older: bool,
    /// The images the Hub offers, once asked.
    pub(super) hub: Option<Vec<HubImage>>,
    loading: bool,
    /// Goes up when the account changes, so a list asked for another account is dropped.
    account: u64,
    /// A download or an import is running.
    importing: bool,
    /// The Hub image whose save-as dialog opens next frame, and whether a frame showed that yet.
    /// The dialog blocks the window, so the row says "Choose where to save it" first.
    asking: Option<(String, bool)>,
    /// The Hub images downloaded since this window started.
    downloaded: Vec<String>,
    /// The Hub image that is being downloaded, which shows its progress in its own row.
    downloading: Option<String>,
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
            building: false,
            deleting: None,
            forgotten: None,
            show_older: false,
            hub: None,
            loading: false,
            account: 0,
            importing: false,
            asking: None,
            downloaded: Vec::new(),
            downloading: None,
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

/// The cross that stops a download in its row.
fn stop_button(ui: &mut Ui, cancel: Option<&AtomicBool>) {
    let Some(cancel) = cancel else {
        return;
    };
    let stopping = cancel.load(Ordering::Relaxed);
    let label = if stopping {
        "Cancelling\u{2026}"
    } else {
        "Cancel the download"
    };
    let button = ui
        .add_enabled_ui(!stopping, |ui| {
            kit::icon_button(ui, kit::Icon::Close, label)
        })
        .inner;
    if button.clicked() {
        cancel.store(true, Ordering::Relaxed);
    }
}

/// Whether `text` can be a SHA-256: 64 hex digits.
fn is_sha256(text: &str) -> bool {
    let text = text.trim();
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether the chosen image is still there, looked at once a second: a file on a hung mount must not
/// stall every frame.
pub(super) fn base_exists(ctx: &Context, base: &Path) -> bool {
    let id = Id::unique(("base-exists", base));
    let now = ctx.input(|input| input.time);
    if let Some((at, found)) = ctx.data(|data| data.get_temp::<(f64, bool)>(id))
        && now - at < 1.0
    {
        ctx.request_repaint_after(Duration::from_secs(1));
        return found;
    }
    let found = base.is_file();
    ctx.data_mut(|data| data.insert_temp(id, (now, found)));
    ctx.request_repaint_after(Duration::from_secs(1));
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

    /// How far a running download or import is, 0 to 1.
    pub fn progress(&self) -> Option<f32> {
        if !self.importing {
            return None;
        }
        Some(self.bar.summary().map_or(0.0, |(_, fraction)| fraction))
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
                            self.hub = Some(images);
                        }
                        Err(why) => self.failure = why,
                    }
                }
                Event::Progress(progress) => self.bar.update(progress, Instant::now()),
                Event::Finished(result) => {
                    self.importing = false;
                    let finished = self.downloading.take();
                    self.bar.clear();
                    let cancelled = self
                        .cancel
                        .take()
                        .is_some_and(|cancel| cancel.load(Ordering::Relaxed));
                    match result {
                        Ok(out) => {
                            // An earlier failed try (a wrong hash) is over once one succeeds.
                            self.failure.clear();
                            self.downloaded.extend(finished);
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
        self.building = false;
        self.new_base = Some(path);
    }

    /// The page: one list of the images on this computer and the ones the Hub offers, with a
    /// radio to choose the one that is written.
    #[allow(clippy::too_many_lines)]
    pub fn show(
        &mut self,
        ui: &mut Ui,
        base: Option<&Path>,
        known: &[PathBuf],
        signed_in: bool,
        locked: bool,
    ) {
        if signed_in && self.hub.is_none() && !self.loading && self.failure.is_empty() {
            self.refresh(ui.ctx().clone());
        }
        if self.building {
            self.build_page(ui, locked);
            return;
        }
        let mut local: Vec<&Path> = known.iter().map(PathBuf::as_path).collect();
        if let Some(base) = base
            && !local.contains(&base)
        {
            local.insert(0, base);
        }
        let hub: &[HubImage] = self.hub.as_deref().unwrap_or_default();
        let shown = if self.show_older {
            hub.len()
        } else {
            hub.len().min(1)
        };
        let mut chosen = None;
        let mut download = None;
        let mut delete = None;
        if local.is_empty() && hub.is_empty() && !self.loading {
            let text = if signed_in {
                "No base image yet. Use a file from this computer, build one, or check the Hub."
            } else {
                "No base image yet. Use a file from this computer or build one. Sign in to see the Hub's images."
            };
            widgets::hint(ui, text);
        }
        let (downloading, summary, cancel) = (
            self.downloading.clone(),
            self.bar.summary(),
            self.cancel.clone(),
        );
        kit::group(ui, |ui| {
            let mut first = true;
            for path in &local {
                if !first {
                    kit::row_line(ui);
                }
                first = false;
                let here = base == Some(*path);
                let exists = base_exists(ui.ctx(), path);
                let name = format::file_name(path);
                let sub = format!(
                    "On this computer \u{b7} {}",
                    path.parent()
                        .map_or_else(String::new, |p| p.display().to_string())
                );
                let row = kit::ListRow::new(&name, &sub)
                    .selected(here)
                    .pick(kit::Pick::Radio)
                    .dim(!exists);
                let (response, ()) = row.show(ui, |ui| {
                    if ui
                        .add_enabled_ui(!locked, |ui| {
                            kit::icon_button(
                                ui,
                                kit::Icon::Trash,
                                "Delete the file from this computer",
                            )
                        })
                        .inner
                        .clicked()
                    {
                        delete = Some(path.to_path_buf());
                    }
                    if kit::icon_button(ui, kit::Icon::Folder, "Show in folder").clicked() {
                        let _ = open::that(path.parent().unwrap_or(path));
                    }
                    if here {
                        if exists {
                            widgets::pill(ui, Tone::Ok, "Ready");
                        } else {
                            widgets::pill(ui, Tone::Error, "File not found");
                        }
                    }
                });
                if response.clicked() && !locked && exists && !here {
                    chosen = Some(path.to_path_buf());
                }
            }
            for image in hub.iter().take(shown) {
                if !first {
                    kit::row_line(ui);
                }
                first = false;
                let name = format!("{} {}", image.name, image.version);
                let running = downloading.as_deref() == Some(image.id.as_str());
                let choosing = self.asking.as_ref().is_some_and(|(id, _)| *id == image.id);
                let have = self.downloaded.contains(&image.id);
                let progress = summary.filter(|_| running);
                let sub = match progress {
                    Some((step, _)) => step.to_owned(),
                    None if choosing => "Choose where to save it\u{2026}".to_owned(),
                    None => format!(
                        "{} \u{b7} {} \u{b7} on the Hub",
                        image.profile,
                        format::bytes(image.size)
                    ),
                };
                let row = kit::ListRow::new(&name, &sub).pick(kit::Pick::Radio);
                let (response, ()) = row.show(ui, |ui| {
                    if running {
                        stop_button(ui, cancel.as_deref());
                        if let Some((_, fraction)) = progress {
                            widgets::hint(ui, &format!("{:.0}%", fraction * 100.0));
                            ui.scope(|ui| {
                                ui.set_max_width(120.0);
                                widgets::progress_bar(ui, fraction);
                            });
                        }
                    } else if have {
                        widgets::pill(ui, Tone::Ok, "Downloaded");
                    } else {
                        ui.add_enabled_ui(!locked && !choosing, |ui| {
                            if kit::icon_button(ui, kit::Icon::Download, "Download and check")
                                .clicked()
                            {
                                download = Some(image.id.clone());
                            }
                        });
                    }
                    if image.latest {
                        widgets::pill(ui, Tone::Info, "Recommended");
                    }
                });
                if response.clicked() && !locked && !running && !choosing && !have {
                    download = Some(image.id.clone());
                }
            }
            if hub.len() > shown {
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    if ui.link(format!("+{} older", hub.len() - shown)).clicked() {
                        self.show_older = true;
                    }
                });
            }
        });
        if self.loading {
            widgets::skeleton(ui, &[(1.0, 30.0)]);
        }
        if let Some(path) = chosen {
            self.adopt(path);
        }
        if let Some(id) = download {
            self.asking = Some((id, false));
        }
        // The first frame shows the row as waiting; the next one opens the blocking dialog.
        if let Some((id, shown)) = self.asking.take() {
            if !shown {
                self.asking = Some((id, true));
                ui.ctx().request_repaint();
            } else if let Some(out) = choose_base_to_save() {
                self.download(id, out, ui.ctx().clone());
            }
        }
        self.delete_question(ui.ctx(), delete);
        self.running_ui(ui);
    }

    /// The page "Build here": the apps to add, a Keeper OS patch and the build.
    fn build_page(&mut self, ui: &mut Ui, locked: bool) {
        self.build_ui(ui, locked);
        self.running_ui(ui);
    }

    /// Whether the page shows the build of an image, which has its own way back.
    pub fn is_building(&self) -> bool {
        self.building
    }

    /// The file is deleted only after the admin confirms.
    fn delete_question(&mut self, ctx: &Context, asked: Option<PathBuf>) {
        if asked.is_some() {
            self.deleting = asked;
        }
        let Some(path) = self.deleting.clone() else {
            return;
        };
        let choice = widgets::confirm(
            ctx,
            "delete-image",
            440.0,
            "Delete this image file?",
            &path.display().to_string(),
            "Delete",
        );
        match choice {
            Some(true) => {
                self.deleting = None;
                match std::fs::remove_file(&path) {
                    Ok(()) => self.forgotten = Some(path),
                    // A file that is gone already is what was asked for.
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                        self.forgotten = Some(path);
                    }
                    Err(error) => self.failure = format!("The file could not be deleted: {error}"),
                }
            }
            Some(false) => self.deleting = None,
            None => {}
        }
    }

    /// An image that was deleted from this computer, until the page takes it.
    pub fn take_forgotten(&mut self) -> Option<PathBuf> {
        self.forgotten.take()
    }

    pub fn open_build(&mut self) {
        self.building = !self.building;
    }

    /// Asks which image file to use. A raw image is used as it is; a download is checked against
    /// its checksum, found beside it or on the Hub, and unpacked next to it.
    pub fn pick_file(&mut self, ctx: &Context) {
        if self.importing {
            return;
        }
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Keeper OS image or download", &["img", "zst"])
            .pick_file()
        else {
            return;
        };
        self.failure.clear();
        let compressed = path
            .extension()
            .is_some_and(|extension| extension.eq_ignore_ascii_case("zst"));
        if !compressed {
            self.adopt(path);
            return;
        }
        // The download is never unpacked without a checksum from a source other than itself.
        let Some(sha256) = self.checksum_for(&path) else {
            "This download has no checksum to check it against. Download it from the Hub, or keep its .sha256 file next to it."
                .clone_into(&mut self.failure);
            return;
        };
        let out = path.with_extension("");
        self.import(path, out, sha256, ctx.clone());
    }

    /// The checksum of a download: the Hub's, when it lists a file of that name, or the first
    /// word of a `.sha256` file beside it.
    fn checksum_for(&self, archive: &Path) -> Option<String> {
        let name = archive.file_name()?.to_string_lossy().into_owned();
        let from_hub = self
            .hub
            .iter()
            .flatten()
            .find(|image| image.filename.as_deref() == Some(name.as_str()))
            .map(|image| image.sha256().to_owned());
        let beside = [format!("{name}.sha256"), format!("{name}.sha256sum")]
            .iter()
            .filter_map(|file| std::fs::read_to_string(archive.with_file_name(file)).ok())
            .find_map(|text| text.split_whitespace().next().map(str::to_owned));
        from_hub
            .into_iter()
            .chain(beside)
            .find(|hash| is_sha256(hash))
    }

    /// The progress of what runs, and the way to stop it.
    fn running_ui(&mut self, ui: &mut Ui) {
        // A download of a Hub image shows its progress and its stop button in its row.
        if !self.importing || self.downloading.is_some() {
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

    fn build_ui(&mut self, ui: &mut Ui, locked: bool) {
        widgets::hint(
            ui,
            "The standard contest apps are always installed. Apps you add here come from Ubuntu. Such an image is for your own use, not for publishing.",
        );
        self.picker.show(ui, locked);
        kit::section_label(ui, "Keeper OS patch");
        let mut choose = false;
        kit::group(ui, |ui| {
            let full = self.patch.as_ref().map(|path| path.display().to_string());
            kit::form_row(ui, "Patch", full.as_deref().unwrap_or(""), |ui, _| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if self.patch.is_some()
                        && Btn::new("Remove")
                            .small()
                            .enabled(!locked)
                            .show(ui)
                            .clicked()
                    {
                        self.patch = None;
                    }
                    choose = Btn::new("Choose patch (.gz)\u{2026}")
                        .small()
                        .enabled(!locked)
                        .show(ui)
                        .clicked();
                    let name = self
                        .patch
                        .as_deref()
                        .map_or_else(|| "None: a plain desktop".to_owned(), format::file_name);
                    widgets::hint(ui, &name);
                });
            });
        });
        if choose
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("Keeper OS patch", &["gz"])
                .pick_file()
        {
            self.patch = Some(path);
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let button = Btn::new("Build the image\u{2026}").primary().small();
            if button
                .enabled(!locked && !self.importing)
                .show(ui)
                .clicked()
                && let Some(out) = choose_base_to_save()
            {
                self.build(out, ui.ctx().clone());
            }
            widgets::hint(ui, "Needs 30 GB free and 15 to 40 minutes.");
        });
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

    pub fn refresh(&mut self, ctx: Context) {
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
        self.downloading = Some(id.clone());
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

    fn import(&mut self, archive: PathBuf, out: PathBuf, sha256: String, ctx: Context) {
        self.start();
        let cancel = self.stoppable(&out);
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
    pub(crate) fn sample_hub(&mut self, images: Vec<HubImage>) {
        self.hub = Some(images);
    }

    /// A download of the Hub image `id` that is `done` of `total` bytes along.
    pub(super) fn sample_download(&mut self, id: &str, done: u64, total: u64) {
        self.importing = true;
        self.downloading = Some(id.to_owned());
        self.cancel = Some(Arc::new(AtomicBool::new(false)));
        let progress = Progress {
            phase: "downloading",
            done,
            total,
            checked: 0,
        };
        self.bar.update(progress, Instant::now());
    }

    pub(super) fn sample_apps(&mut self, apps: &[(&str, &str, &str)], chosen: &[&str]) {
        self.picker.sample(apps, chosen);
    }

    pub(super) fn sample_adopt(&mut self, path: PathBuf) {
        self.adopt(path);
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
    fn a_download_is_unpacked_only_with_a_checksum_from_beside_it_or_the_hub() {
        let dir = tempfile::tempdir().expect("folder");
        let archive = dir.path().join("keeper-os.img.zst");
        let mut screen = Screen::default();
        assert_eq!(screen.checksum_for(&archive), None);
        // Not a checksum: refused.
        std::fs::write(
            dir.path().join("keeper-os.img.zst.sha256"),
            "not a hash  file",
        )
        .expect("file");
        assert_eq!(screen.checksum_for(&archive), None);
        let hash = "ab".repeat(32);
        std::fs::write(
            dir.path().join("keeper-os.img.zst.sha256"),
            format!("{hash}  keeper-os.img.zst\n"),
        )
        .expect("file");
        assert_eq!(screen.checksum_for(&archive), Some(hash));
        std::fs::remove_file(dir.path().join("keeper-os.img.zst.sha256")).expect("remove");
        let listed: HubImage = serde_json::from_value(serde_json::json!({
            "id": "1", "name": "Keeper OS", "version": "1.0", "profile": "p", "size": 1,
            "filename": "keeper-os.img.zst", "url": "", "sha256": "cd".repeat(32)
        }))
        .expect("image");
        screen.hub = Some(vec![listed]);
        assert_eq!(screen.checksum_for(&archive), Some("cd".repeat(32)));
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
            ..Screen::default()
        };
        let late = Event::Images(screen.account, Ok(Vec::new()));
        screen.forget_account();
        assert!(screen.hub.is_none());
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
        let mut screen = Screen::default();
        let archive = dir.path().join("missing.zst");
        screen.import(archive, out.clone(), "00".repeat(32), Context::default());
        finish(&mut screen);
        assert_ne!(screen.failure, "");
        assert_eq!(screen.take_new_base(), None);
        assert!(!out.exists());
    }
}
