//! What the pages share: the profile being edited, the base image and the choices of the window.
//! The same state, with the same rules, as `state.svelte.ts` of the earlier web window.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::i18n::tr;
use ck_admin_core::{Error, Profile};
use serde::{Deserialize, Serialize};

use crate::theme::{Look, Mode, Theme};

/// What is remembered between runs, in `window.json` in the Forge folder.
#[derive(Default, Serialize, Deserialize)]
struct Remembered {
    base_path: Option<PathBuf>,
    /// The image files used before, for the list of base images.
    #[serde(default)]
    images: Vec<PathBuf>,
    theme: Option<Theme>,
    mode: Option<Mode>,
    /// The language of the window, by its code; none is English.
    language: Option<String>,
    /// The developer tools switch of the settings, once it was used: shows virtual disks and the
    /// write into a file. Until then a build from develop has them on and any other has them off.
    developer_tools: Option<bool>,
    /// How earlier versions kept it, set by hand: `true` still turns the tools on. They also wrote
    /// `false` by themselves, so that says nothing.
    #[serde(default, skip_serializing)]
    dev_tools: bool,
}

/// How many earlier image files the list remembers.
const MAX_IMAGES: usize = 8;

const REMEMBERED: &str = "window.json";

// Independent flags of the window, not states of one thing.
#[allow(clippy::struct_excessive_bools)]
pub struct AppState {
    /// The profile being edited. Replace it with `use_profile`, never directly.
    pub profile: Option<Profile>,
    /// Where the profile is saved. Building needs it, because the registry and the wallpaper sit
    /// next to it.
    pub profile_path: Option<PathBuf>,
    /// The profile as it was last saved or loaded, to tell whether it changed since.
    saved: Option<String>,
    /// Goes up when another profile is taken in, so editors read their typed text from it again.
    pub profile_revision: u64,
    /// Why the profile must not be saved now: typed text that is not in the profile yet, or a
    /// request that is still writing the file. The contest page sets it every frame.
    pub blocked: Option<String>,
    base_path: Option<PathBuf>,
    images: Vec<PathBuf>,
    /// A stick was written and read back in this run.
    pub written: bool,
    /// The admin signed in to the Hub: sticks made now report to it.
    pub hub_email: Option<String>,
    /// The organization (slug and name) the signed-in admin works in. Pages that hold one
    /// organization's lists drop them when it changes, as they do for another account.
    pub hub_org: Option<(String, String)>,
    /// The contest, team and site chosen on the page "Sticks to write".
    pub pick: WritePick,
    /// Something long is running (an import, a download or a write), so other buttons wait.
    pub busy: bool,
    /// Goes up when a wallpaper file is replaced; replacing keeps the name, so previews watch this.
    pub wallpaper_revision: u64,
    look: Look,
    language: Option<String>,
    /// Light or dark was chosen; until then the window follows the system.
    mode_chosen: bool,
    /// The Forge folder, or none to remember and save nothing (tests and screenshots).
    data: Option<PathBuf>,
    /// The developer tools switch, when it was used.
    developer_tools: Option<bool>,
}

/// Whether this build came from the develop pipeline, which says so when it builds.
fn preview_build() -> bool {
    option_env!("CK_FORGE_DEVELOP").is_some()
}

/// Writes beside `path` and renames, so a window that stops halfway leaves the old file whole.
fn replace(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let temporary = path.with_extension("tmp");
    let mut file = File::create(&temporary)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    std::fs::rename(&temporary, path)
}

/// How often a stick tells the Hub it is alive. Not a setting: every profile gets this.
const HEARTBEAT_S: u64 = 20;

/// A profile as this window keeps it: the fixed heartbeat, and no limit on when the stick key works
/// (the window has no way to set one, so an older limit would be a hidden rule).
fn normalised(mut profile: Profile) -> Profile {
    profile.settings.api.heartbeat_s = HEARTBEAT_S;
    profile.stick_key_window = None;
    // A profile has no contest, team or site; an older one that still holds them loses them here,
    // and they leave the file when it is next saved. The sticks page chooses them for each write.
    profile.without_contest();
    profile
}

/// What a write takes besides the profile: the contest and the team and site of the sticks.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WritePick {
    pub contest: ck_admin_core::ContestChoice,
    pub team: String,
    pub site: String,
}

fn text_of(profile: &Profile) -> Option<String> {
    serde_json::to_string(profile).ok()
}

impl AppState {
    /// Starts with a new profile to fill in, and what the last run remembered in `data`.
    pub fn load(data: Option<PathBuf>) -> Self {
        let remembered: Remembered = data
            .as_ref()
            .and_then(|folder| std::fs::read(folder.join(REMEMBERED)).ok())
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default();
        // Only a window with a Forge folder sets it: tests and screenshots share the process.
        if let Some(code) = &remembered.language {
            crate::i18n::set(code);
        }
        Self {
            profile: Some(normalised(Profile::template())),
            profile_path: None,
            saved: None,
            profile_revision: 0,
            blocked: None,
            base_path: remembered.base_path,
            images: remembered.images,
            written: false,
            hub_email: None,
            hub_org: None,
            pick: WritePick::default(),
            busy: false,
            wallpaper_revision: 0,
            look: Look {
                theme: remembered.theme.unwrap_or_default(),
                mode: remembered.mode.unwrap_or_default(),
            },
            mode_chosen: remembered.mode.is_some(),
            language: remembered.language,
            data,
            developer_tools: remembered
                .developer_tools
                .or(remembered.dev_tools.then_some(true)),
        }
    }

    /// The Forge folder, when this window may use it.
    pub fn data(&self) -> Option<&Path> {
        self.data.as_deref()
    }

    pub fn dev_tools(&self) -> bool {
        self.developer_tools.unwrap_or_else(preview_build)
    }

    pub fn set_dev_tools(&mut self, on: bool) {
        self.developer_tools = Some(on);
        self.remember();
    }

    /// The language code of the window: English until another is chosen.
    pub fn language(&self) -> &str {
        self.language.as_deref().unwrap_or("en")
    }

    pub fn set_language(&mut self, code: &str) {
        crate::i18n::set(code);
        self.language = Some(code.to_owned());
        self.remember();
    }

    pub fn look(&self) -> Look {
        self.look
    }

    pub fn set_theme(&mut self, theme: Theme) {
        self.look.theme = theme;
        self.remember();
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.look.mode = mode;
        self.mode_chosen = true;
        self.remember();
    }

    pub fn follows_system(&self) -> bool {
        !self.mode_chosen
    }

    pub fn clear_mode(&mut self) {
        self.mode_chosen = false;
        self.remember();
    }

    pub fn follow_system(&mut self, dark: bool) {
        if !self.mode_chosen {
            self.look.mode = if dark { Mode::Dark } else { Mode::Light };
        }
    }

    pub fn base_path(&self) -> Option<&Path> {
        self.base_path.as_deref()
    }

    pub fn set_base_path(&mut self, path: Option<PathBuf>) {
        if self.base_path != path {
            if let Some(path) = &path {
                self.images.retain(|known| known != path);
                self.images.insert(0, path.clone());
                self.images.truncate(MAX_IMAGES);
            }
            self.base_path = path;
            self.remember();
        }
    }

    /// The image files used before, newest first.
    pub fn known_images(&self) -> &[PathBuf] {
        &self.images
    }

    /// Drops an image file that was deleted; it stops being the base image too.
    pub fn forget_image(&mut self, path: &Path) {
        self.images.retain(|known| known != path);
        if self.base_path.as_deref() == Some(path) {
            self.base_path = None;
        }
        self.remember();
    }

    /// Forgets what the window keeps between runs: the look, the mode, the language, the developer
    /// tools and the base image. Profiles and the files beside them are not touched.
    pub fn reset_window(&mut self) {
        self.look.theme = Theme::default();
        self.language = None;
        crate::i18n::set("en");
        self.mode_chosen = false;
        self.developer_tools = None;
        self.base_path = None;
        self.images.clear();
        self.remember();
    }

    fn remember(&self) {
        let Some(folder) = &self.data else {
            return;
        };
        let remembered = Remembered {
            base_path: self.base_path.clone(),
            images: self.images.clone(),
            theme: Some(self.look.theme),
            mode: self.mode_chosen.then_some(self.look.mode),
            language: self.language.clone(),
            developer_tools: self.developer_tools,
            dev_tools: false,
        };
        // A choice that cannot be written lasts until the window closes.
        if let Ok(bytes) = serde_json::to_vec_pretty(&remembered) {
            let _ = std::fs::create_dir_all(folder);
            let _ = replace(&folder.join(REMEMBERED), &bytes);
        }
    }

    /// Takes a profile in as the one being edited. `path` is where it came from, none for a new one.
    pub fn use_profile(&mut self, profile: Profile, path: Option<PathBuf>) {
        let profile = normalised(profile);
        self.saved = path.as_ref().and_then(|_| text_of(&profile));
        self.profile = Some(profile);
        self.profile_path = path;
        self.profile_revision += 1;
        self.blocked = None;
    }

    /// Whether the profile has edits that are not saved.
    pub fn is_unsaved(&self) -> bool {
        self.profile
            .as_ref()
            .is_some_and(|profile| text_of(profile) != self.saved)
    }

    /// Whether there is anything to lose: edits to a saved profile, or changes to a new one.
    pub fn has_edits(&self) -> bool {
        if self.profile_path.is_some() {
            return self.is_unsaved();
        }
        self.profile.as_ref().and_then(text_of) != text_of(&normalised(Profile::template()))
    }

    /// Saves the profile being edited and returns where it is. A profile that was saved or opened
    /// is saved to the same file. A new one goes into the Forge folder, in a folder of its own,
    /// and keeps that place from then on. The error says why a profile was not saved.
    pub fn save_profile(&mut self) -> Result<PathBuf, String> {
        if let Some(path) = self.profile_path.clone() {
            self.save_profile_to(path.clone())?;
            return Ok(path);
        }
        let profile = self.saveable()?;
        let data = self
            .data
            .as_ref()
            .ok_or_else(|| tr("state.no_forge_folder").to_owned())?;
        let (path, saved) = crate::folder::save_in(data, profile, None)?;
        self.saved = text_of(&saved);
        self.profile = Some(saved);
        self.profile_path = Some(path.clone());
        Ok(path)
    }

    /// Saves the profile to `path` and edits that file from then on.
    pub fn save_profile_to(&mut self, path: PathBuf) -> Result<(), String> {
        let profile = self.saveable()?;
        profile.save(&path).map_err(|e| e.message())?;
        self.saved = text_of(profile);
        self.profile_path = Some(path);
        Ok(())
    }

    /// The profile, when nothing stops it from being saved.
    fn saveable(&self) -> Result<&Profile, String> {
        // Otherwise text that was typed would be left out and an older value saved.
        if let Some(why) = &self.blocked {
            return Err(why.clone());
        }
        let profile = self
            .profile
            .as_ref()
            .ok_or_else(|| tr("state.no_profile").to_owned())?;
        let problems = profile.problems();
        if problems.is_empty() {
            Ok(profile)
        } else {
            Err(Error::InvalidProfile(problems).message())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_profile_is_unsaved_until_it_is_saved_in_the_forge_folder() {
        let data = tempfile::tempdir().expect("folder");
        let mut state = AppState::load(Some(data.path().to_owned()));
        assert!(state.is_unsaved());
        let path = state.save_profile().expect("saved");
        assert!(path.starts_with(data.path()));
        assert!(!state.is_unsaved());
        state.profile.as_mut().expect("profile").name = "Other".to_owned();
        assert!(state.is_unsaved());
        assert_eq!(state.save_profile().expect("same file"), path);
        assert!(!state.is_unsaved());
    }

    #[test]
    fn a_profile_taken_in_has_the_fixed_heartbeat_and_no_key_limit() {
        let mut state = AppState::load(None);
        let mut profile = Profile::template();
        profile.settings.api.heartbeat_s = 3;
        profile.stick_key_window = Some(ck_admin_core::StickKeyWindow {
            valid_from: String::new(),
            valid_until: String::new(),
        });
        state.use_profile(profile, None);
        let profile = state.profile.as_ref().expect("profile");
        assert_eq!(profile.settings.api.heartbeat_s, 20);
        assert!(profile.stick_key_window.is_none());
    }

    #[test]
    fn an_older_profile_loses_its_contest_team_and_site_when_it_is_saved_again() {
        let data = tempfile::tempdir().expect("folder");
        let mut state = AppState::load(Some(data.path().to_owned()));
        let mut old = Profile::template();
        "Cup".clone_into(&mut old.settings.contest.name);
        "Alpha".clone_into(&mut old.settings.team);
        "Hall".clone_into(&mut old.settings.site);
        state.use_profile(old, None);
        let path = state.save_profile().expect("saved");
        let saved = Profile::load(&path).expect("loads");
        assert_eq!(saved.settings.contest.name, "");
        assert!(saved.settings.team.is_empty() && saved.settings.site.is_empty());
    }

    #[test]
    fn a_blocked_or_invalid_profile_is_not_saved_and_leaves_nothing() {
        let data = tempfile::tempdir().expect("folder");
        let mut state = AppState::load(Some(data.path().to_owned()));
        state.blocked = Some("fix the contest end".to_owned());
        assert_eq!(state.save_profile(), Err("fix the contest end".to_owned()));
        state.blocked = None;
        state
            .profile
            .as_mut()
            .expect("profile")
            .settings
            .branding
            .bookmarks
            .push(ck_protocol::Bookmark {
                title: String::new(),
                url: String::new(),
            });
        let why = state.save_profile().expect_err("invalid");
        assert!(
            why.starts_with("The profile has the following problems:\n- "),
            "{why}"
        );
        assert!(state.profile_path.is_none());
        assert!(!data.path().join("profiles").exists());
    }

    #[test]
    fn a_choice_that_cannot_be_written_leaves_the_remembered_file_whole() {
        let data = tempfile::tempdir().expect("folder");
        let mut state = AppState::load(Some(data.path().to_owned()));
        state.set_base_path(Some(PathBuf::from("base.img")));
        // A folder where the new file would be written makes the writing fail.
        std::fs::create_dir(data.path().join("window.tmp")).expect("in the way");
        state.set_theme(Theme::Classic);
        let again = AppState::load(Some(data.path().to_owned()));
        assert_eq!(again.base_path(), Some(Path::new("base.img")));
        assert_eq!(again.look().theme, Theme::Modern);
    }

    #[test]
    fn the_development_switch_is_only_set_by_hand_and_survives_a_rewrite() {
        let data = tempfile::tempdir().expect("folder");
        assert!(!AppState::load(Some(data.path().to_owned())).dev_tools());
        std::fs::write(data.path().join(REMEMBERED), r#"{"dev_tools":true}"#).expect("file");
        let mut state = AppState::load(Some(data.path().to_owned()));
        assert!(state.dev_tools());
        state.set_theme(Theme::Classic);
        assert!(AppState::load(Some(data.path().to_owned())).dev_tools());
        // The switch wins over the old key, and stays after a restart.
        let mut state = AppState::load(Some(data.path().to_owned()));
        state.set_dev_tools(false);
        assert!(!AppState::load(Some(data.path().to_owned())).dev_tools());
        // An earlier version wrote `false` by itself: that is no choice, and nothing is kept as one.
        std::fs::write(data.path().join(REMEMBERED), r#"{"dev_tools":false}"#).expect("file");
        assert_eq!(
            AppState::load(Some(data.path().to_owned())).developer_tools,
            None
        );
    }

    #[test]
    fn the_look_and_the_base_image_are_remembered() {
        let data = tempfile::tempdir().expect("folder");
        let mut state = AppState::load(Some(data.path().to_owned()));
        state.follow_system(true);
        assert_eq!(state.look().mode, Mode::Dark);
        state.set_base_path(Some(PathBuf::from("base.img")));
        state.set_theme(Theme::Classic);
        state.set_mode(Mode::Light);
        let mut again = AppState::load(Some(data.path().to_owned()));
        again.follow_system(true);
        assert_eq!(again.look(), state.look());
        assert_eq!(again.base_path(), Some(Path::new("base.img")));
    }

    #[test]
    fn clear_mode_restores_following_system_and_persists_choice() {
        let data = tempfile::tempdir().expect("folder");
        let mut state = AppState::load(Some(data.path().to_owned()));
        assert!(state.follows_system());
        state.follow_system(true);
        assert_eq!(state.look().mode, Mode::Dark);
        assert!(state.follows_system());

        state.set_theme(Theme::Classic);
        state.set_mode(Mode::Light);
        assert!(!state.follows_system());
        state.follow_system(true);
        assert_eq!(state.look().mode, Mode::Light);

        state.clear_mode();
        assert!(state.follows_system());
        state.follow_system(true);
        assert_eq!(state.look().mode, Mode::Dark);

        let mut reloaded = AppState::load(Some(data.path().to_owned()));
        assert!(reloaded.follows_system());
        assert_eq!(reloaded.look().theme, Theme::Classic);
        reloaded.follow_system(true);
        assert_eq!(reloaded.look().mode, Mode::Dark);
    }

    #[test]
    fn resetting_the_window_forgets_its_choices_and_keeps_the_profile() {
        let data = tempfile::tempdir().expect("folder");
        let mut state = AppState::load(Some(data.path().to_owned()));
        state.set_base_path(Some(PathBuf::from("base.img")));
        state.set_theme(Theme::Classic);
        state.set_mode(Mode::Light);
        state.set_dev_tools(!preview_build());
        state.profile.as_mut().expect("profile").name = "Keep me".to_owned();
        state.reset_window();
        let again = AppState::load(Some(data.path().to_owned()));
        for state in [&state, &again] {
            assert!(state.follows_system() && state.base_path().is_none());
            assert_eq!(state.known_images(), [] as [PathBuf; 0]);
            assert_eq!(state.look().theme, Theme::default());
            assert_eq!(state.dev_tools(), preview_build());
        }
        assert_eq!(state.profile.as_ref().expect("profile").name, "Keep me");
    }

    #[test]
    fn recording_retention_survives_save_and_save_to() {
        let data = tempfile::tempdir().expect("folder");
        let mut state = AppState::load(Some(data.path().to_owned()));
        state
            .profile
            .as_mut()
            .expect("profile")
            .settings
            .recording
            .retention_days = Some(1);
        let path = state.save_profile().expect("saved");
        assert_eq!(
            Profile::load(&path)
                .expect("load")
                .settings
                .recording
                .retention_days,
            Some(1)
        );
        let copy = data.path().join("copy.json");
        state.save_profile_to(copy.clone()).expect("save_to");
        assert_eq!(
            Profile::load(&copy)
                .expect("load copy")
                .settings
                .recording
                .retention_days,
            Some(1)
        );
    }
}
