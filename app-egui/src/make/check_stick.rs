//! The "Check stick" page: compares a stick's read-only system partitions (EFI, CKROOT, CKVERITY)
//! against the original OS image without mounting or writing to the stick.
//!
//! Image files are read directly in a background thread. Raw disks are read through `ck-forge stick
//! check` started with administrator rights (reusing [`super::stick_job`]'s helper launcher), which
//! reports progress and the final [`StickCheck`] through a temporary JSON file.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread;
use std::time::{Duration, Instant};

use ck_admin_core::{CheckProgress, CheckStage, EfiCheck, PartitionCheck, StickCheck, check_stick};
use ck_writer::Disk;
use eframe::egui::{Align, Context, Layout, Ui};
use serde::Deserialize;

use crate::i18n::{tenths, tr, trf, trn};
use crate::kit;
use crate::make::{format, stick_job};
use crate::widgets::{self, Btn, Tone};

#[derive(Clone, PartialEq, Eq)]
enum Target {
    Disk(u32),
    File(PathBuf),
}

enum Event {
    Disks(Result<Vec<Disk>, String>),
    Progress(CheckProgress),
    Done(Result<StickCheck, String>),
}

#[derive(Deserialize)]
struct HelperProgress {
    state: String,
    stage: Option<CheckStage>,
    done: Option<u64>,
    total: Option<u64>,
    report: Option<StickCheck>,
    message: Option<String>,
}

#[derive(Default)]
pub struct Screen {
    /// Override reference image; falls back to the window's currently selected base image.
    image_override: Option<PathBuf>,
    target: Option<Target>,
    /// Identity of the selected disk when it was listed, so a stick that takes its number later is not mistaken for it.
    disk_token: Option<String>,
    /// The reference image the current `result` was computed against.
    result_image: Option<PathBuf>,
    disks: Vec<Disk>,
    disks_loaded: bool,
    disks_error: Option<String>,
    running: bool,
    progress: Option<CheckProgress>,
    result: Option<Result<StickCheck, String>>,
    events: Option<Receiver<Event>>,
    sender: Option<Sender<Event>>,
}

impl Screen {
    /// Whether a stick check is currently in flight.
    pub fn busy(&self) -> bool {
        self.running
    }

    /// Refreshes the disk list when opening the page.
    pub fn enter(&mut self, ctx: &Context) {
        self.refresh_disks(ctx);
    }

    /// Forgets the selection and its result when the listed disk with the selected number is not the one that was picked
    /// (replaced, or gone), so a result is never shown for another stick.
    fn drop_result_of_a_changed_disk(&mut self) {
        if let Some(Target::Disk(number)) = &self.target {
            let same = self
                .disks
                .iter()
                .find(|d| d.number == *number)
                .is_some_and(|d| Some(d.identity_token()) == self.disk_token);
            if !same {
                self.target = None;
                self.result = None;
            }
        }
    }

    /// Drains any updates sent by background worker threads.
    pub fn receive(&mut self) {
        let Some(rx) = &self.events else {
            return;
        };
        let events: Vec<_> = rx.try_iter().collect();
        for event in events {
            match event {
                Event::Disks(Ok(disks)) => {
                    self.disks = disks;
                    if !self.running {
                        self.drop_result_of_a_changed_disk();
                    }
                    self.disks_loaded = true;
                    self.disks_error = None;
                }
                Event::Disks(Err(why)) => {
                    self.disks.clear();
                    self.disks_loaded = true;
                    self.disks_error = Some(why);
                }
                Event::Progress(progress) => {
                    self.progress = Some(progress);
                }
                Event::Done(outcome) => {
                    self.running = false;
                    self.progress = None;
                    self.result = Some(outcome);
                    self.drop_result_of_a_changed_disk();
                }
            }
        }
    }

    fn channel(&mut self) -> Sender<Event> {
        if let Some(tx) = &self.sender {
            return tx.clone();
        }
        let (tx, rx) = channel();
        self.sender = Some(tx.clone());
        self.events = Some(rx);
        tx
    }

    fn refresh_disks(&mut self, ctx: &Context) {
        let tx = self.channel();
        let ctx = ctx.clone();
        thread::spawn(move || {
            let outcome = ck_writer::list_disks().map_err(|e| e.to_string());
            let _ = tx.send(Event::Disks(outcome));
            ctx.request_repaint();
        });
    }

    fn start(&mut self, image: PathBuf, target: Target, ctx: &Context) {
        self.running = true;
        self.progress = Some(CheckProgress {
            stage: CheckStage::Efi,
            done: 0,
            total: 0,
        });
        self.result = None;
        self.result_image = Some(image.clone());
        let tx = self.channel();
        let ctx = ctx.clone();
        let token = self.disk_token.clone();
        thread::spawn(move || {
            let outcome = match target {
                Target::File(path) => run_file(&image, &path, &tx, &ctx),
                Target::Disk(number) => {
                    run_disk_elevated(&image, number, token.as_deref(), &tx, &ctx)
                }
            };
            let _ = tx.send(Event::Done(outcome));
            ctx.request_repaint();
        });
    }

    /// Renders the Check stick page.
    pub fn show(&mut self, ui: &mut Ui, default_base: Option<&Path>, locked: bool) {
        if !self.disks_loaded && self.events.is_none() {
            self.refresh_disks(ui.ctx());
        }
        widgets::note(ui, Tone::Info, tr("check.intro"));

        let image = self
            .image_override
            .as_deref()
            .or(default_base)
            .map(Path::to_path_buf);

        kit::group(ui, |ui| {
            let label = image
                .as_deref()
                .map_or_else(|| tr("check.none_chosen").to_owned(), format::file_name);
            kit::form_row(
                ui,
                tr("check.reference_image"),
                tr("check.reference_image_hint"),
                |ui, _| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if Btn::new(tr("check.choose"))
                            .small()
                            .enabled(!locked)
                            .show(ui)
                            .clicked()
                            && let Some(path) = rfd::FileDialog::new()
                                .add_filter(tr("check.disk_images"), &["img", "raw"])
                                .pick_file()
                        {
                            self.image_override = Some(path);
                            self.result = None;
                        }
                        widgets::strong(ui, &label);
                    });
                },
            );

            kit::row_line(ui);
            let target_label = match &self.target {
                Some(Target::Disk(number)) => trf("check.disk", &[("number", number)]),
                Some(Target::File(path)) => format::file_name(path),
                None => tr("check.none_chosen").to_owned(),
            };
            kit::form_row(
                ui,
                tr("check.stick_to_check"),
                tr("check.stick_to_check_hint"),
                |ui, _| {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if Btn::new(tr("check.choose_file"))
                            .small()
                            .enabled(!locked)
                            .show(ui)
                            .clicked()
                            && let Some(path) = rfd::FileDialog::new()
                                .add_filter(tr("check.disk_images"), &["img", "raw"])
                                .pick_file()
                        {
                            self.target = Some(Target::File(path));
                            self.result = None;
                        }
                        if Btn::new(tr("check.refresh"))
                            .small()
                            .enabled(!locked)
                            .show(ui)
                            .clicked()
                        {
                            self.refresh_disks(ui.ctx());
                        }
                        widgets::strong(ui, &target_label);
                    });
                },
            );
        });

        self.show_disk_list(ui, locked);

        let can_start = !locked && !self.running && image.is_some() && self.target.is_some();
        if let (Some(img), Some(target)) = (image, self.target.clone()) {
            if Btn::new(tr("check.check_stick"))
                .primary()
                .enabled(can_start)
                .show(ui)
                .clicked()
            {
                self.start(img, target, ui.ctx());
            }
        } else {
            Btn::new(tr("check.check_stick"))
                .primary()
                .enabled(false)
                .show(ui);
        }

        if let Some(progress) = self.progress {
            show_progress(ui, progress);
        }
        if let Some(outcome) = self.result_for(default_base) {
            show_result(ui, outcome);
        }
    }

    /// A result belongs to the image it was checked against, not to whatever is chosen now.
    fn result_for(&self, default_base: Option<&Path>) -> Option<&Result<StickCheck, String>> {
        let shown = self.image_override.as_deref().or(default_base);
        self.result
            .as_ref()
            .filter(|_| self.result_image.as_deref() == shown)
    }

    fn show_disk_list(&mut self, ui: &mut Ui, locked: bool) {
        if let Some(error) = &self.disks_error {
            widgets::hint(ui, &trf("check.disks_error", &[("error", error)]));
            return;
        }
        if self.disks.is_empty() {
            widgets::hint(ui, tr("check.no_disks"));
            return;
        }
        kit::group(ui, |ui| {
            for (at, disk) in self.disks.iter().enumerate() {
                if at > 0 {
                    kit::row_line(ui);
                }
                let selected = self.target == Some(Target::Disk(disk.number));
                let name = disk
                    .friendly_name
                    .as_deref()
                    .unwrap_or(tr("check.usb_disk"));
                let title = trf(
                    "check.disk_title",
                    &[("number", &disk.number), ("name", &name)],
                );
                let subtitle = format!(
                    "{} GB \u{b7} {}",
                    tenths(disk.size / 100_000_000),
                    disk.bus_type
                );
                let (_, ()) = kit::ListRow::new(&title, &subtitle)
                    .icon(kit::Icon::Usb)
                    .show(ui, |ui| {
                        let text = if selected {
                            tr("check.selected")
                        } else {
                            tr("check.select")
                        };
                        if Btn::new(text)
                            .small()
                            .enabled(!locked && !selected)
                            .show(ui)
                            .clicked()
                        {
                            self.target = Some(Target::Disk(disk.number));
                            self.disk_token = Some(disk.identity_token());
                            self.result = None;
                        }
                    });
            }
        });
    }
}

fn show_progress(ui: &mut Ui, progress: CheckProgress) {
    #[allow(clippy::cast_precision_loss)]
    let fraction = if progress.total == 0 {
        0.0
    } else {
        (progress.done as f32 / progress.total as f32).clamp(0.0, 1.0)
    };
    widgets::text(
        ui,
        &trf("check.checking", &[("stage", &progress.stage.label())]),
    );
    widgets::progress_bar(ui, fraction);
}

fn show_result(ui: &mut Ui, outcome: &Result<StickCheck, String>) {
    match outcome {
        Err(why) => widgets::note(ui, Tone::Error, why),
        Ok(report) => {
            if report.is_ok() {
                widgets::note(ui, Tone::Ok, tr("check.matches"));
            } else {
                widgets::note(ui, Tone::Error, tr("check.no_match"));
            }
            kit::group(ui, |ui| {
                show_efi_row(ui, &report.efi);
                kit::row_line(ui);
                show_partition_row(ui, "CKROOT", &report.root);
                if let Some(verity) = &report.verity {
                    kit::row_line(ui);
                    show_partition_row(ui, "CKVERITY", verity);
                }
            });
        }
    }
}

fn show_efi_row(ui: &mut Ui, efi: &EfiCheck) {
    let (tone, badge, detail) = match efi {
        EfiCheck::Ok { files, ignored } => {
            let detail = if ignored.is_empty() {
                trn("check.files_match", *files as u64, &[])
            } else {
                trn(
                    "check.files_match_ignored",
                    *files as u64,
                    &[("ignored", &ignored.len())],
                )
            };
            (Tone::Ok, tr("check.ok"), detail)
        }
        EfiCheck::Mismatch {
            added,
            missing,
            modified,
            ..
        } => (
            Tone::Error,
            tr("check.mismatch"),
            trf(
                "check.efi_changes",
                &[
                    ("added", &added.len()),
                    ("missing", &missing.len()),
                    ("modified", &modified.len()),
                ],
            ),
        ),
        EfiCheck::Missing => (
            Tone::Error,
            tr("check.missing"),
            tr("check.no_efi").to_owned(),
        ),
        EfiCheck::Duplicate { count } => (
            Tone::Error,
            tr("check.mismatch"),
            trf("check.efi_duplicate", &[("count", count)]),
        ),
        EfiCheck::Unreadable { reason } => (Tone::Error, tr("check.unreadable"), reason.clone()),
    };
    kit::form_row(ui, "EFI", &detail, |ui, _| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            widgets::pill(ui, tone, badge);
        });
    });
    match efi {
        EfiCheck::Ok { ignored, .. } => {
            for path in ignored {
                widgets::hint(ui, &trf("check.ignored_path", &[("path", path)]));
            }
        }
        EfiCheck::Mismatch {
            added,
            missing,
            modified,
            ignored,
        } => {
            for path in added {
                widgets::hint(ui, &trf("check.added_path", &[("path", path)]));
            }
            for path in missing {
                widgets::hint(ui, &trf("check.missing_path", &[("path", path)]));
            }
            for path in modified {
                widgets::hint(ui, &trf("check.modified_path", &[("path", path)]));
            }
            for path in ignored {
                widgets::hint(ui, &trf("check.ignored_path", &[("path", path)]));
            }
        }
        _ => {}
    }
}

fn show_partition_row(ui: &mut Ui, name: &str, check: &PartitionCheck) {
    let (tone, badge, detail) = match check {
        PartitionCheck::Ok { bytes, sha256 } => {
            let short = sha256.get(..12).unwrap_or(sha256);
            (
                Tone::Ok,
                tr("check.ok"),
                trf("check.partition_ok", &[("bytes", bytes), ("hash", &short)]),
            )
        }
        PartitionCheck::Mismatch {
            bytes, first_diff, ..
        } => (
            Tone::Error,
            tr("check.mismatch"),
            trf(
                "check.first_difference",
                &[("bytes", bytes), ("at", first_diff)],
            ),
        ),
        PartitionCheck::SizeMismatch { expected, actual } => (
            Tone::Error,
            tr("check.mismatch"),
            trf(
                "check.size_mismatch",
                &[("expected", expected), ("actual", actual)],
            ),
        ),
        PartitionCheck::Missing => (
            Tone::Error,
            tr("check.missing"),
            tr("check.no_partition").to_owned(),
        ),
        PartitionCheck::Duplicate { count } => (
            Tone::Error,
            tr("check.mismatch"),
            trf(
                "check.partition_duplicate",
                &[("count", count), ("name", &name)],
            ),
        ),
        PartitionCheck::Unexpected => (
            Tone::Error,
            tr("check.unexpected"),
            tr("check.unexpected_detail").to_owned(),
        ),
        PartitionCheck::Unreadable { reason } => {
            (Tone::Error, tr("check.unreadable"), reason.clone())
        }
    };
    kit::form_row(ui, name, &detail, |ui, _| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            widgets::pill(ui, tone, badge);
        });
    });
}

fn run_file(
    image: &Path,
    stick: &Path,
    tx: &Sender<Event>,
    ctx: &Context,
) -> Result<StickCheck, String> {
    let mut last = Instant::now();
    let mut last_stage = None;
    check_stick(image, stick, |progress| {
        if last_stage != Some(progress.stage)
            || progress.done == progress.total
            || last.elapsed() >= Duration::from_millis(200)
        {
            last_stage = Some(progress.stage);
            last = Instant::now();
            let _ = tx.send(Event::Progress(progress));
            ctx.request_repaint();
        }
    })
    .map_err(|e| stick_job::explain(e.message(), cfg!(target_os = "macos")))
}

fn run_disk_elevated(
    image: &Path,
    disk: u32,
    token: Option<&str>,
    tx: &Sender<Event>,
    ctx: &Context,
) -> Result<StickCheck, String> {
    let exe = stick_job::forge_exe()?;
    stick_job::check_helper(&exe)?;
    let work = tempfile::tempdir().map_err(|e| trf("check.temp_folder", &[("error", &e)]))?;
    let progress_file = work.path().join("check-progress.json");
    let quote_path = |path: &Path| {
        if cfg!(windows) {
            stick_job::quote(path)
        } else {
            Ok(path.display().to_string())
        }
    };
    let mut arguments = vec![
        "stick".to_owned(),
        "check".to_owned(),
        "--image".to_owned(),
        quote_path(image)?,
        "--disk".to_owned(),
        disk.to_string(),
        "--progress-file".to_owned(),
        quote_path(&progress_file)?,
    ];
    // The helper refuses a disk that is not the one picked in the list (same number, other stick).
    if let Some(token) = token {
        arguments.extend(["--confirmed".to_owned(), token.to_owned()]);
    }
    let mut child = stick_job::start_elevated(&exe, &arguments)?;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if let Some(state) = read_progress(&progress_file)
            && let (Some(stage), Some(done), Some(total)) = (state.stage, state.done, state.total)
        {
            let _ = tx.send(Event::Progress(CheckProgress { stage, done, total }));
            ctx.request_repaint();
        }
        thread::sleep(Duration::from_millis(300));
    };
    match read_progress(&progress_file) {
        Some(HelperProgress {
            state,
            report: Some(report),
            ..
        }) if state == "done" => Ok(report),
        Some(HelperProgress {
            message: Some(why), ..
        }) => Err(stick_job::explain(why, cfg!(target_os = "macos"))),
        _ if !status.success() => Err(tr("check.refused").to_owned()),
        _ => Err(tr("check.no_result").to_owned()),
    }
}

fn read_progress(path: &Path) -> Option<HelperProgress> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}
