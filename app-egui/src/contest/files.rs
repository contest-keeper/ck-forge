//! The "Files" card: files for the contestant's Desktop or Documents.

use std::path::PathBuf;

use ck_admin_core::{ProfileFile, add_file, remove_file};
use ck_protocol::{FileTarget, MAX_DOC_PACKAGES, MAX_STICK_FILES, MAX_STICK_FILES_TOTAL_BYTES};
use eframe::egui::{self, Align, Layout, Ui};

use super::library::{self, Library};
use super::{forms, lists};
use crate::i18n::{tr, trf, trn};
use crate::kit::{self, Icon, ListRow, Pick};
use crate::state::AppState;
use crate::widgets::{self, Btn, Tone};

const FOLDERS: [(FileTarget, &str); 2] = [
    (FileTarget::Desktop, "files.folder_desktop"),
    (FileTarget::Documents, "files.folder_documents"),
];

pub struct Files {
    /// Where the file being added goes.
    target: FileTarget,
    failure: String,
    /// The file whose removal waits for a second click, and the profile it belongs to: another
    /// profile with a file of the same name must not show the confirmation.
    confirming: Option<(Option<PathBuf>, String)>,
    /// The dialog "Add a file", while it is open.
    adding: Option<AddDialog>,
    /// The window with every file is open.
    view_all: bool,
    search: String,
}

impl Default for Files {
    fn default() -> Self {
        Self {
            target: FileTarget::Desktop,
            failure: String::new(),
            confirming: None,
            adding: None,
            view_all: false,
            search: String::new(),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AddTab {
    Hub,
    Computer,
}

/// What the dialog "Add a file" holds.
struct AddDialog {
    tab: AddTab,
    /// The file chosen on this computer.
    source: Option<PathBuf>,
    /// The ids ticked in the Hub's library.
    ticked: Vec<String>,
    search: String,
}

/// What a row asks for.
enum Asked {
    Remove(String),
    Confirm(String),
    Cancel,
}

/// Files shown on the page before "View all\u{2026}".
const FIRST_FILES: usize = 4;
/// The height of the lists in the windows.
const WINDOW_LIST: f32 = 400.0;

fn megabytes(bytes: u64) -> String {
    crate::i18n::tenths(bytes * 10 / (1024 * 1024))
}

impl Files {
    /// The section "Files for contestants": the Hub's documents and the files from this computer in
    /// one list, with the button that adds a file.
    pub fn show(&mut self, ui: &mut Ui, state: &mut AppState, library: &mut Library) {
        let Some(profile) = &state.profile else {
            return;
        };
        let used: u64 = state.profile_path.as_ref().map_or_default(|path| {
            profile
                .files
                .iter()
                .filter_map(|file| std::fs::metadata(copy_of(path, file)).ok())
                .map(|meta| meta.len())
                .sum()
        });
        let used = used + library.picked_bytes();
        let local = profile.files.len();
        let max_picks = MAX_DOC_PACKAGES.min(MAX_STICK_FILES.saturating_sub(local));
        let count = local + library.picked_count();
        let sizes = trn(
            "files.sizes",
            MAX_STICK_FILES as u64,
            &[
                ("count", &count),
                ("used", &megabytes(used)),
                ("total", &(MAX_STICK_FILES_TOTAL_BYTES / (1024 * 1024))),
            ],
        );
        let desc = trf("files.tick_hint", &[("sizes", &sizes)]);
        let full = count >= MAX_STICK_FILES;
        let mut open_add = false;
        forms::section_head(ui, tr("files.title"), &desc, |ui| {
            let add = Btn::new(tr("files.add_ellipsis"))
                .primary()
                .small()
                .enabled(!full);
            open_add = add
                .show(ui)
                .on_disabled_hover_text(trn("files.stick_max", MAX_STICK_FILES as u64, &[]))
                .clicked();
        });
        let ctx = ui.ctx().clone();
        let mut asked = None;
        kit::group(ui, |ui| {
            library.picker_rows(ui, state, &ctx, "", FIRST_FILES, max_picks, |ui, budget| {
                self.local_rows(ui, state, "", budget, &mut asked);
            });
            kit::row_line(ui);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                widgets::hint(
                    ui,
                    &trn("files.count", MAX_STICK_FILES as u64, &[("count", &count)]),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.add_space(8.0);
                    if Btn::new(tr("files.view_all")).small().show(ui).clicked() {
                        self.view_all = true;
                    }
                });
            });
            library.picker_footer(ui, state, &ctx);
        });
        library.picker_notes(ui);
        widgets::note(ui, Tone::Error, &self.failure);

        if self.view_all {
            self.all_window(&ctx, state, library, &sizes, &mut asked);
        }
        match asked {
            Some(Asked::Remove(name)) => {
                self.confirming = Some((state.profile_path.clone(), name));
            }
            Some(Asked::Cancel) => self.confirming = None,
            Some(Asked::Confirm(name)) => self.remove(state, &name),
            None => {}
        }
        if open_add {
            self.adding = Some(AddDialog {
                tab: AddTab::Hub,
                source: None,
                ticked: Vec::new(),
                search: String::new(),
            });
        }
        self.dialog(&ctx, state, library);
    }

    /// The window with every file, found by the search, and all their actions.
    fn all_window(
        &mut self,
        ctx: &egui::Context,
        state: &AppState,
        library: &mut Library,
        sizes: &str,
        asked: &mut Option<Asked>,
    ) {
        let local = state.profile.as_ref().map_or(0, |p| p.files.len());
        let max_picks = MAX_DOC_PACKAGES.min(MAX_STICK_FILES.saturating_sub(local));
        let mut search = std::mem::take(&mut self.search);
        let this = &*self;
        let ((), done, closed, dismissed) = widgets::dialog_parts(
            ctx,
            "all-files",
            640.0,
            tr("files.title"),
            false,
            |ui| {
                kit::group(ui, |ui| {
                    ui.add_space(6.0);
                    lists::search_row(ui, &mut search, tr("files.search"), sizes);
                    ui.add_space(6.0);
                    kit::separator(ui);
                    egui::ScrollArea::vertical()
                        .id_salt("all-files")
                        .max_height(WINDOW_LIST)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = 0.0;
                            let term = search.clone();
                            library.picker_rows(
                                ui,
                                state,
                                ctx,
                                &term,
                                usize::MAX,
                                max_picks,
                                |ui, budget| {
                                    this.local_rows(ui, state, &term, budget, asked);
                                },
                            );
                        });
                    library.picker_footer(ui, state, ctx);
                });
            },
            |ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    Btn::new(tr("common.done")).primary().show(ui).clicked()
                })
                .inner
            },
            true,
        );
        self.search = search;
        if done || closed || dismissed {
            self.view_all = false;
            self.search.clear();
        }
    }

    /// The group "Other": files added from this computer. They are always on the stick, so the box
    /// is ticked; clearing it asks to remove the file.
    fn local_rows(
        &self,
        ui: &mut Ui,
        state: &AppState,
        search: &str,
        budget: &mut usize,
        asked: &mut Option<Asked>,
    ) {
        let Some(profile) = &state.profile else {
            return;
        };
        let files: Vec<&ProfileFile> = profile
            .files
            .iter()
            .filter(|file| lists::matches(search, &[&file.name]))
            .collect();
        if files.is_empty() || *budget == 0 {
            return;
        }
        library::group_title(ui, tr("files.group_other"));
        for (at, file) in files.into_iter().enumerate() {
            if *budget == 0 {
                break;
            }
            *budget -= 1;
            if at > 0 {
                kit::row_line(ui);
            }
            let copy = state
                .profile_path
                .as_deref()
                .map(|path| copy_of(path, file));
            let size = copy
                .as_ref()
                .and_then(|copy| std::fs::metadata(copy).ok())
                .map_or_else(String::new, |meta| size_text(meta.len()));
            let folder = FOLDERS
                .iter()
                .find(|(target, _)| *target == file.target)
                .map_or("files.folder_documents", |(_, name)| name);
            let sub = trf("files.local_sub", &[("folder", &tr(folder))]);
            let confirming = self.is_confirming(state.profile_path.as_ref(), &file.name);
            let (response, ()) = ListRow::new(&file.name, &sub)
                .pick(Pick::Box)
                .selected(true)
                .plain()
                .show(ui, |ui| {
                    if confirming {
                        if Btn::new(tr("common.cancel")).small().show(ui).clicked() {
                            *asked = Some(Asked::Cancel);
                        }
                        if Btn::new(tr("common.remove"))
                            .danger()
                            .small()
                            .show(ui)
                            .clicked()
                        {
                            *asked = Some(Asked::Confirm(file.name.clone()));
                        }
                    } else {
                        widgets::hint(ui, &size);
                        // Only what a viewer shows: opening a program here would run it.
                        if let Some(copy) = copy.filter(|copy| is_viewable(copy))
                            && kit::icon_button(ui, Icon::Eye, tr("files.open")).clicked()
                        {
                            let _ = open::that(copy);
                        }
                    }
                });
            if response.clicked() && !confirming {
                *asked = Some(Asked::Remove(file.name.clone()));
            }
        }
    }

    /// The dialog "Add a file": files from the Hub's library, or one from this computer.
    fn dialog(&mut self, ctx: &egui::Context, state: &mut AppState, library: &mut Library) {
        let Some(dialog) = self.adding.take() else {
            return;
        };
        // The body runs before the footer, so the two never hold it at once.
        let dialog = std::cell::RefCell::new(dialog);
        let local = state.profile.as_ref().map_or(0, |p| p.files.len());
        let stick_room = MAX_STICK_FILES.saturating_sub(local + library.picked_count());
        let hub_room = stick_room.min(MAX_DOC_PACKAGES.saturating_sub(library.picked_count()));
        let mut target = self.target;
        let mut choose = false;
        let reason = library.cannot_add(state);
        let saving = library.is_saving();
        let ((), (cancel, add), closed, dismissed) = widgets::dialog_parts(
            ctx,
            "add-file",
            520.0,
            tr("files.add_title"),
            false,
            |ui| {
                let mut dialog = dialog.borrow_mut();
                let dialog = &mut *dialog;
                kit::segmented(
                    ui,
                    &mut dialog.tab,
                    &[
                        (AddTab::Hub, tr("files.tab_hub")),
                        (AddTab::Computer, tr("files.tab_computer")),
                    ],
                );
                match dialog.tab {
                    AddTab::Hub => {
                        hub_tab(
                            ui,
                            ctx,
                            library,
                            dialog,
                            reason.as_deref(),
                            hub_room,
                            stick_room,
                        );
                    }
                    AddTab::Computer => {
                        choose = computer_tab(ui, dialog.source.as_deref(), &mut target);
                    }
                }
            },
            |ui| {
                let dialog = dialog.borrow();
                let mut out = (false, false);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let (label, ready) = match dialog.tab {
                        AddTab::Hub => {
                            let n = dialog.ticked.len();
                            (trn("files.add_n", n as u64, &[]), n > 0 && !saving)
                        }
                        AddTab::Computer => (
                            tr("files.add").to_owned(),
                            dialog.source.is_some() && stick_room > 0,
                        ),
                    };
                    out.1 = Btn::new(&label).primary().enabled(ready).show(ui).clicked();
                    out.0 = Btn::new(tr("common.cancel")).show(ui).clicked();
                });
                out
            },
            true,
        );
        let mut dialog = dialog.into_inner();
        self.target = target;
        if choose && let Some(other) = rfd::FileDialog::new().pick_file() {
            dialog.source = Some(other);
        }
        if add {
            match dialog.tab {
                AddTab::Hub => library.add_picks(ctx, state, &dialog.ticked),
                AddTab::Computer => {
                    if let Some(source) = dialog.source.take() {
                        self.add(state, &[source]);
                    }
                }
            }
        } else if !(cancel || closed || dismissed) {
            self.adding = Some(dialog);
        }
    }

    /// Whether the row of `file` in the profile at `profile_path` waits for the second click.
    fn is_confirming(&self, profile_path: Option<&PathBuf>, file: &str) -> bool {
        self.confirming
            .as_ref()
            .is_some_and(|(owner, name)| owner.as_ref() == profile_path && name == file)
    }

    /// Copies the files next to the profile, which is saved first so that it has a place, and
    /// saves the list.
    fn add(&mut self, state: &mut AppState, sources: &[PathBuf]) {
        self.failure.clear();
        let path = match state.save_profile() {
            Ok(path) => path,
            Err(why) => {
                self.failure = why;
                return;
            }
        };
        let Some(profile) = &mut state.profile else {
            return;
        };
        for source in sources {
            let added = add_file(
                &path,
                profile,
                source,
                self.target,
                MAX_STICK_FILES_TOTAL_BYTES,
            );
            if let Err(error) = added {
                self.failure = error.to_string();
                break;
            }
        }
        if let Err(why) = state.save_profile() {
            self.failure = why;
        }
    }

    fn remove(&mut self, state: &mut AppState, name: &str) {
        self.failure.clear();
        self.confirming = None;
        // Saved first: when the profile cannot be saved, the file on disk still lists this copy,
        // so it must not be deleted.
        if let Err(why) = state.save_profile() {
            self.failure = why;
            return;
        }
        let (Some(path), Some(profile)) = (state.profile_path.clone(), &mut state.profile) else {
            return;
        };
        if let Err(error) = remove_file(&path, profile, name) {
            self.failure = error.to_string();
        }
        if let Err(why) = state.save_profile() {
            self.failure = why;
        }
    }
}

/// The tab "From the Hub library": the search and the files not picked yet.
fn hub_tab(
    ui: &mut Ui,
    ctx: &egui::Context,
    library: &mut Library,
    dialog: &mut AddDialog,
    reason: Option<&str>,
    hub_room: usize,
    stick_room: usize,
) {
    if let Some(why) = reason {
        widgets::hint(ui, why);
        return;
    }
    kit::group(ui, |ui| {
        ui.add_space(6.0);
        lists::search_row(ui, &mut dialog.search, tr("files.search_library"), "");
        ui.add_space(6.0);
        kit::separator(ui);
        egui::ScrollArea::vertical()
            .id_salt("add-from-hub")
            .max_height(300.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let term = dialog.search.clone();
                library.addable_rows(ui, ctx, &term, &mut dialog.ticked, hub_room);
            });
    });
    if hub_room == 0 {
        let message = if stick_room == 0 {
            trn("files.stick_max", MAX_STICK_FILES as u64, &[])
        } else {
            trn("files.library_max", MAX_DOC_PACKAGES as u64, &[])
        };
        widgets::hint(ui, &message);
    }
}

/// The tab "From this computer": the chosen file and where it goes on the stick. True when the admin
/// asks to choose a file.
fn computer_tab(ui: &mut Ui, source: Option<&std::path::Path>, target: &mut FileTarget) -> bool {
    let mut choose = false;
    kit::group(ui, |ui| {
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.add_space(12.0);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 1.0;
                match source {
                    Some(source) => {
                        let name = source
                            .file_name()
                            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                        let place = source
                            .parent()
                            .map_or_else(String::new, |dir| dir.display().to_string());
                        let size = std::fs::metadata(source)
                            .map_or_else(|_| String::new(), |m| size_text(m.len()));
                        widgets::strong(ui, &name);
                        widgets::hint(ui, &format!("{place} \u{b7} {size}"));
                    }
                    None => {
                        widgets::hint(ui, tr("files.none_chosen"));
                    }
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(12.0);
                let label = if source.is_some() {
                    tr("files.choose_another")
                } else {
                    tr("files.choose")
                };
                choose = Btn::new(label).small().show(ui).clicked();
            });
        });
        ui.add_space(6.0);
    });
    // Extension point: the Hub-library upload adds "Where should it live?" here, with "Only in this
    // profile" (what this tab does) and "In the Hub library". Not shown until that path exists.
    widgets::strong(ui, tr("files.put_in"));
    kit::segmented(ui, target, &FOLDERS.map(|(folder, key)| (folder, tr(key))));
    choose
}

fn copy_of(profile_path: &std::path::Path, file: &ProfileFile) -> PathBuf {
    ck_admin_core::folder_of(profile_path)
        .join(ck_admin_core::FILES_FOLDER)
        .join(&file.name)
}

/// Whether the system viewer only shows the file: a page, a PDF, text or a picture.
fn is_viewable(path: &std::path::Path) -> bool {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase);
    matches!(
        extension.as_deref(),
        Some("pdf" | "html" | "htm" | "txt" | "md" | "png" | "jpg" | "jpeg")
    )
}

fn size_text(bytes: u64) -> String {
    const MB: u64 = 1024 * 1024;
    if bytes >= MB {
        format!("{} MB", crate::i18n::tenths(bytes * 10 / MB))
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ck_admin_core::Profile;

    /// A window state with a saved profile and a file to add.
    fn sample() -> (tempfile::TempDir, AppState, PathBuf) {
        let data = tempfile::tempdir().expect("folder");
        let mut state = AppState::load(Some(data.path().to_owned()));
        state.use_profile(Profile::template(), None);
        let source = data.path().join("handout.pdf");
        std::fs::write(&source, b"%PDF").expect("source");
        (data, state, source)
    }

    #[test]
    fn an_added_file_is_kept_with_the_profile_and_listed_in_the_saved_file() {
        let (_data, mut state, source) = sample();
        let mut files = Files {
            target: FileTarget::Documents,
            ..Files::default()
        };
        files.add(&mut state, &[source]);
        assert_eq!(files.failure, "");

        let path = state.profile_path.clone().expect("saved");
        let saved = Profile::load(&path).expect("load");
        assert_eq!(saved.files.len(), 1);
        assert_eq!(saved.files[0].target, FileTarget::Documents);
        assert_eq!(
            std::fs::read(copy_of(&path, &saved.files[0])).expect("copy"),
            b"%PDF"
        );
    }

    #[test]
    fn a_refused_file_says_why_and_the_files_before_it_stay() {
        let (data, mut state, source) = sample();
        let mut files = Files::default();
        let folder = data.path().join("a-folder");
        std::fs::create_dir(&folder).expect("folder");
        files.add(&mut state, &[source.clone(), folder, source]);
        assert!(files.failure.contains("not a file"), "{}", files.failure);
        assert_eq!(state.profile.as_ref().expect("profile").files.len(), 1);
    }

    #[test]
    fn removing_deletes_the_copy_and_the_entry_from_the_saved_file() {
        let (_data, mut state, source) = sample();
        let mut files = Files::default();
        files.add(&mut state, &[source]);
        let path = state.profile_path.clone().expect("saved");
        let copy = copy_of(&path, &state.profile.as_ref().expect("profile").files[0]);
        files.confirming = Some((state.profile_path.clone(), "handout.pdf".to_owned()));
        files.remove(&mut state, "handout.pdf");
        assert!(!copy.exists() && files.confirming.is_none());
        assert_eq!(Profile::load(&path).expect("load").files.len(), 0);
    }

    #[test]
    fn nothing_is_removed_while_the_profile_cannot_be_saved() {
        let (_data, mut state, source) = sample();
        let mut files = Files::default();
        files.add(&mut state, &[source]);
        let path = state.profile_path.clone().expect("saved");
        let copy = copy_of(&path, &state.profile.as_ref().expect("profile").files[0]);
        state.blocked = Some("fix the contest end".to_owned());
        files.remove(&mut state, "handout.pdf");
        assert_eq!(files.failure, "fix the contest end");
        assert!(copy.exists());
        assert_eq!(state.profile.as_ref().expect("profile").files.len(), 1);
    }

    #[test]
    fn a_confirmation_belongs_to_its_profile() {
        let (data, mut state, source) = sample();
        let mut files = Files::default();
        files.add(&mut state, &[source]);
        let first = state.profile_path.clone();
        files.confirming = Some((first.clone(), "handout.pdf".to_owned()));
        let asks = |files: &Files, state: &AppState| {
            files.is_confirming(state.profile_path.as_ref(), "handout.pdf")
        };
        assert!(asks(&files, &state));
        // Another profile that has a file of the same name.
        state.profile_path = Some(data.path().join("other").join("contest-profile.json"));
        assert!(!asks(&files, &state));
    }

    #[test]
    fn only_files_a_viewer_shows_get_an_eye() {
        for name in ["a.PDF", "b.html", "c.txt", "d.png"] {
            assert!(is_viewable(std::path::Path::new(name)), "{name}");
        }
        for name in ["run.exe", "x.bat", "noext", "p.tar.zst"] {
            assert!(!is_viewable(std::path::Path::new(name)), "{name}");
        }
    }

    #[test]
    fn sizes_are_short() {
        assert_eq!(size_text(1), "1 KB");
        assert_eq!(size_text(1536), "2 KB");
        assert_eq!(size_text(3 * 1024 * 1024 + 200_000), "3.1 MB");
    }
}
