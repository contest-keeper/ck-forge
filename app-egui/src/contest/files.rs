//! The "Files" card: files for the contestant's Desktop or Documents.

use std::path::PathBuf;

use ck_admin_core::{ProfileFile, add_file, remove_file};
use ck_protocol::{FileTarget, MAX_STICK_FILES, MAX_STICK_FILES_TOTAL_BYTES};
use eframe::egui::{Align, Layout, Ui};

use crate::kit::{self, Icon};
use crate::state::AppState;
use crate::theme::tokens;
use crate::widgets::{self, Btn, Tone};

const FOLDERS: [(FileTarget, &str); 2] = [
    (FileTarget::Desktop, "Desktop"),
    (FileTarget::Documents, "Documents"),
];

pub struct Files {
    /// Where the files added next go.
    target: FileTarget,
    failure: String,
    /// The file whose removal waits for a second click, and the profile it belongs to: another
    /// profile with a file of the same name must not show the confirmation.
    confirming: Option<(Option<PathBuf>, String)>,
}

impl Default for Files {
    fn default() -> Self {
        Self {
            target: FileTarget::Desktop,
            failure: String::new(),
            confirming: None,
        }
    }
}

/// What a row asks for.
enum Asked {
    Remove(String),
    Confirm(String),
    Cancel,
}

impl Files {
    pub fn show(&mut self, ui: &mut Ui, state: &mut AppState) {
        let Some(profile) = &state.profile else {
            return;
        };
        let used: u64 = state
            .profile_path
            .as_ref()
            .map(|path| {
                profile
                    .files
                    .iter()
                    .filter_map(|file| std::fs::metadata(copy_of(path, file)).ok())
                    .map(|meta| meta.len())
                    .sum()
            })
            .unwrap_or_default();
        let note = format!(
            "{} of {MAX_STICK_FILES} files \u{b7} {} of {} MB. Handouts, input data, templates: they stay on this computer and need a recent Keeper OS image.",
            profile.files.len(),
            size_text(used),
            MAX_STICK_FILES_TOTAL_BYTES / (1024 * 1024)
        );
        kit::section_label_note(ui, "Files from this computer", &note);
        let mut asked = None;
        let mut pick = false;
        kit::group(ui, |ui| {
            for file in &profile.files {
                let size = state
                    .profile_path
                    .as_ref()
                    .and_then(|path| std::fs::metadata(copy_of(path, file)).ok())
                    .map_or_else(String::new, |meta| size_text(meta.len()));
                let folder = file.target.folder().unwrap_or("Docs");
                let confirming = self.is_confirming(state.profile_path.as_ref(), &file.name);
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(12.0);
                    widgets::strong(ui, &file.name);
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(8.0);
                        if confirming {
                            if Btn::new("Cancel").small().show(ui).clicked() {
                                asked = Some(Asked::Cancel);
                            }
                            if Btn::new("Remove").danger().small().show(ui).clicked() {
                                asked = Some(Asked::Confirm(file.name.clone()));
                            }
                        } else if kit::icon_button(ui, Icon::Trash, "Remove this file\u{2026}")
                            .clicked()
                        {
                            asked = Some(Asked::Remove(file.name.clone()));
                        }
                        widgets::hint(ui, &format!("{folder} \u{b7} {size}"));
                        // Only what a viewer shows: opening a program here would run it.
                        let copy = state
                            .profile_path
                            .as_deref()
                            .map(|path| copy_of(path, file));
                        if let Some(copy) = copy.filter(|copy| is_viewable(copy))
                            && kit::icon_button(ui, Icon::Eye, "Open the file").clicked()
                        {
                            let _ = open::that(copy);
                        }
                    });
                });
                ui.add_space(4.0);
                kit::separator(ui);
            }
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(12.0);
                ui.allocate_ui(egui_size(ui), |ui| {
                    widgets::select(ui, "file-target", &mut self.target, &FOLDERS);
                });
                pick = Btn::new("+ Add from this computer\u{2026}")
                    .small()
                    .show(ui)
                    .clicked();
            });
            ui.add_space(4.0);
        });
        widgets::note(ui, Tone::Error, &self.failure);

        match asked {
            Some(Asked::Remove(name)) => {
                self.confirming = Some((state.profile_path.clone(), name));
            }
            Some(Asked::Cancel) => self.confirming = None,
            Some(Asked::Confirm(name)) => self.remove(state, &name),
            None => {}
        }
        if pick && let Some(sources) = rfd::FileDialog::new().pick_files() {
            self.add(state, &sources);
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
        let tenths = bytes * 10 / MB;
        format!("{}.{} MB", tenths / 10, tenths % 10)
    } else {
        format!("{} KB", bytes.div_ceil(1024))
    }
}

fn egui_size(ui: &Ui) -> eframe::egui::Vec2 {
    eframe::egui::vec2(180.0, tokens(ui.ctx()).s.input)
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
