//! The "Make sticks" page: the base image, the sticks, the write and the old keys, as
//! `MakePage.svelte` of the earlier window had them.

mod add_to_hub;
mod apps_picker;
pub mod contest_pick;
pub mod format;
pub mod images;
mod progress;
mod stick_job;
pub mod sticks;
pub mod write;

use eframe::egui::{Context, Ui};

use crate::kit;
use crate::state::AppState;
use crate::widgets::{self, Tone};

#[derive(Default)]
pub struct Page {
    pub(crate) images: images::Screen,
    write: write::Screen,
    sticks: sticks::Screen,
    add: add_to_hub::Screen,
    /// The admin the old keys were listed for.
    pub(crate) email: Option<String>,
    /// The organization (slug) they were listed for.
    org: Option<String>,
    /// Whether the chosen base image file is still there.
    base_found: bool,
}

impl Page {
    /// Called every frame, whatever page is shown: takes what the worker threads reported, so a
    /// write that ends while another page is open still counts.
    pub fn poll(&mut self, ctx: &Context, state: &mut AppState) {
        self.images.receive();
        self.sticks.receive();
        self.add.receive();
        self.write.receive(ctx);
        // A write changes the registry file, and what the Hub has.
        if self.write.writing() {
            self.add.forget();
        }
        self.follow(ctx, state);
        if let Some((previous, retire, account)) = self.write.take_finished() {
            self.sticks
                .after_write(previous, retire, account.as_deref(), ctx);
        }
        // The sidebar asks every frame; the file is looked at once a second.
        self.base_found = state
            .base_path()
            .is_some_and(|base| images::base_exists(ctx, base));
        state.written |= self.write.written;
        state.busy = self.locked() || self.sticks.busy();
    }

    /// Whether something runs that the steps wait for: a write with its old keys, a download or an
    /// import. A build does not stop a write from an image that is already there.
    fn locked(&self) -> bool {
        self.write.writing()
            || self.images.busy()
            || self.sticks.retiring_old()
            || self.add.adding()
    }

    /// Passes a new base image to the shared state, and the shared state to the steps.
    fn follow(&mut self, ctx: &Context, state: &mut AppState) {
        if let Some(base) = self.images.take_new_base() {
            state.set_base_path(Some(base));
            self.write.base_replaced();
        }
        if let Some(gone) = self.images.take_forgotten() {
            state.forget_image(&gone);
            self.write.base_replaced();
        }
        let org = state.hub_org.as_ref().map(|(slug, _)| slug.clone());
        if self.email != state.hub_email || self.org != org {
            self.email.clone_from(&state.hub_email);
            self.org = org;
            // A contest chosen from one account's Hub is not another account's.
            state.pick = crate::state::WritePick::default();
            self.sticks.forget();
            self.add.forget();
            self.images.forget_account();
        }
        self.write.follow(
            state.base_path(),
            state.profile_path.as_deref(),
            state.hub_email.as_deref(),
            &state.pick,
            ctx,
        );
    }

    /// The page "Base image".
    pub fn show_image(&mut self, ui: &mut Ui, state: &mut AppState) {
        let signed_in = state.hub_email.is_some();
        let locked = self.locked();
        let known = state.known_images().to_vec();
        self.images
            .show(ui, state.base_path(), &known, signed_in, locked);
        // A file chosen just now counts before the next step is drawn.
        self.follow(ui.ctx(), state);
        self.write.dialog_ui(ui.ctx(), Self::profile_name(state));
    }

    /// The page "Sticks to write".
    pub fn show_sticks(&mut self, ui: &mut Ui, state: &mut AppState) {
        Self::profile_note(ui, state);
        // The sticks can be chosen while the image downloads; only the write waits for it.
        let locked = self.locked() && !self.images.busy();
        if self.images.busy() {
            widgets::hint(
                ui,
                "Writing starts when the Keeper OS download has finished.",
            );
        }
        self.follow(ui.ctx(), state);
        let dev = state.dev_tools();
        self.write.sticks_ui(ui, locked, dev);
        self.write.dialog_ui(ui.ctx(), Self::profile_name(state));
    }

    fn profile_name(state: &AppState) -> &str {
        state
            .profile
            .as_ref()
            .map_or("", |profile| profile.name.as_str())
    }

    /// How far the download of the base image is, while one runs: for the sidebar.
    pub fn download_progress(&self) -> Option<f32> {
        self.images.progress()
    }

    /// Whether the base image is there and no download or import still changes it.
    pub fn image_ready(&self) -> bool {
        // A deleted file is no base image, though the page still shows it as "File not found".
        self.base_found && !self.images.busy()
    }

    /// Whether sticks are being written, which nothing of the steps may change.
    pub fn writing(&self) -> bool {
        self.write.writing()
    }

    /// How many sticks are chosen for the write.
    pub fn chosen_sticks(&self) -> usize {
        self.write.chosen.len()
    }

    /// Whether "Erase and write" can be asked for from the sticks page.
    pub fn can_ask_erase(&self, state: &AppState) -> bool {
        state.profile_path.is_some() && self.write.can_ask_erase(self.locked())
    }

    pub fn ask_erase(&mut self) {
        self.write.ask_erase();
    }

    /// True once when a write has started, so the window can show its page.
    pub fn take_started(&mut self) -> bool {
        self.write.take_started()
    }

    pub fn open_build(&mut self) {
        self.images.open_build();
    }

    /// Whether the page shows the build of an image.
    pub fn is_building(&self) -> bool {
        self.images.is_building()
    }

    pub fn pick_image_file(&mut self, ctx: &Context) {
        self.images.pick_file(ctx);
    }

    pub fn refresh_images(&mut self, ctx: &Context) {
        self.images.refresh(ctx.clone());
    }

    /// The page "Review and write".
    pub fn show_write(&mut self, ui: &mut Ui, state: &mut AppState) {
        Self::profile_note(ui, state);
        let locked = self.locked();
        self.follow(ui.ctx(), state);
        let name = state
            .profile
            .as_ref()
            .map_or("", |profile| profile.name.as_str());
        let dev = state.dev_tools();
        self.write.rebind(dev);
        // Opened directly, this page must still say why writing is off without a sign-in.
        self.write.key_ui(ui);
        self.review_card(ui, state);
        self.write.erase_ui(ui, name, locked);
        self.write.dialog_ui(ui.ctx(), name);
        // Where the window cannot write sticks, this is the only write from the saved profile.
        if dev || !write::CAN_WRITE {
            let title = if dev {
                "Test run: write into a file"
            } else {
                "Write into an image file"
            };
            widgets::details(ui, title, |ui| self.write.file_ui(ui, locked));
        }
    }

    /// What is about to be written, as the design lists it, so the admin can check before erasing.
    fn review_card(&self, ui: &mut Ui, state: &AppState) {
        let Some(profile) = state.profile.as_ref() else {
            return;
        };
        let base = state
            .base_path()
            .map_or_else(|| "None chosen".to_owned(), format::file_name);
        let wifi = profile
            .settings
            .wifi
            .as_ref()
            .map_or_else(|| "None (wired)".to_owned(), |wifi| wifi.ssid.clone());
        let sticks = self.write.chosen.len();
        let items = [
            ("Profile", profile.name.clone()),
            ("Contest", state.pick.contest.name.clone()),
            ("Base image", base),
            ("Wi-Fi", wifi),
            (
                "Sticks",
                if sticks == 0 {
                    "None selected".to_owned()
                } else {
                    format!("{sticks} selected")
                },
            ),
        ];
        kit::group(ui, |ui| {
            for (at, (label, value)) in items.iter().enumerate() {
                if at > 0 {
                    kit::row_line(ui);
                }
                let shown = if value.is_empty() { "Not set" } else { value };
                kit::form_row(ui, label, "", |ui, _| {
                    ui.with_layout(
                        eframe::egui::Layout::right_to_left(eframe::egui::Align::Center),
                        |ui| {
                            widgets::strong(ui, shown);
                        },
                    );
                });
            }
        });
    }

    fn profile_note(ui: &mut Ui, state: &AppState) {
        if state.profile_path.is_none() {
            widgets::note(
                ui,
                Tone::Warn,
                "Please save the profile first: open the Contest and profile step, choose or edit a profile and select Save.",
            );
        }
    }

    /// What the make pages report, for the notice strip.
    pub fn notices(&self, retire: bool) -> Vec<(Tone, &str)> {
        let old = (Tone::Error, self.sticks.old_failure.as_str());
        if retire {
            return vec![(Tone::Error, self.sticks.failure()), old];
        }
        vec![
            (Tone::Error, self.images.failure()),
            (Tone::Error, self.write.failure.as_str()),
            old,
            (Tone::Ok, self.write.success.as_str()),
        ]
    }

    /// A new setup starts: the last write's banner and its "done" mark no longer describe it.
    pub fn new_setup(&mut self, state: &mut AppState) {
        self.write.success.clear();
        self.write.written = false;
        state.written = false;
    }

    /// Clears transient state when leaving the Retire sticks page.
    pub fn leave_retire(&mut self) {
        self.sticks.leave();
    }

    /// Makes the page "Add sticks to Hub" read the files and ask the Hub again.
    pub fn enter_add(&mut self) {
    /// A new setup starts: the last write's banner and its "done" mark no longer describe it.
    pub fn new_setup(&mut self, state: &mut AppState) {
        self.write.success.clear();
        self.write.written = false;
        state.written = false;
    }

        self.add.forget();
    }

    /// The profile was saved: the image is asked again whether it can read it.
    pub fn profile_saved(&mut self, ctx: &Context) {
        self.write.profile_saved(ctx);
    }

    /// The page that adds written sticks to the Hub.
    pub fn show_add(&mut self, ui: &mut Ui, state: &AppState) {
        // Not during a write: the files then hold sticks that are not written yet.
        if self.write.writing() {
            widgets::note(
                ui,
                Tone::Warn,
                "Sticks are being written. Please wait until the write has finished.",
            );
            return;
        }
        let locked = self.locked();
        let profile = state.profile_path.as_deref();
        let email = state.hub_email.as_deref();
    /// The profile was saved: the image is asked again whether it can read it.
    pub fn profile_saved(&mut self, ctx: &Context) {
        self.write.profile_saved(ctx);
    }

        self.add.show(ui, state.data(), profile, email, locked);
    }

    /// The page that retires the keys of old sticks.
    pub fn show_retire(&mut self, ui: &mut Ui, state: &AppState) {
        if state.hub_email.is_none() {
            widgets::note(
                ui,
                Tone::Warn,
                "Please sign in to the Hub (bottom left) to retire old sticks.",
            );
            return;
        }
        self.sticks.show(ui, self.locked());
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn a_new_setup_drops_the_banner_of_the_last_write() {
        let mut page = Page::default();
        let mut state = AppState::load(None);
        page.write.success = "Written and read back on the stick in 5:14.".to_owned();
        page.write.written = true;
        page.poll(&Context::default(), &mut state);
        assert!(state.written);
        page.new_setup(&mut state);
        page.poll(&Context::default(), &mut state);
        assert!(!state.written);
        assert!(page.notices(false).iter().all(|(_, text)| text.is_empty()));
    }

    #[test]
    fn a_chosen_image_becomes_the_base_of_the_window_and_of_the_next_write() {
        let mut page = Page::default();
        let mut state = AppState::load(None);
        page.images.sample_adopt(PathBuf::from("new.img"));
        page.poll(&Context::default(), &mut state);
        assert_eq!(state.base_path(), Some(std::path::Path::new("new.img")));
        assert_eq!(page.write.base, Some(PathBuf::from("new.img")));
        // An image deleted from the computer stops being the base and is not listed again.
        state.forget_image(std::path::Path::new("new.img"));
        assert!(state.base_path().is_none() && state.known_images().is_empty());
    }

    #[test]
    fn a_new_setup_drops_the_banner_of_the_last_write() {
        let mut page = Page::default();
        let mut state = AppState::load(None);
        page.write.success = "Written and read back on the stick in 5:14.".to_owned();
        page.write.written = true;
        page.poll(&Context::default(), &mut state);
        assert!(state.written);
        page.new_setup(&mut state);
        page.poll(&Context::default(), &mut state);
        assert!(!state.written);
        assert!(page.notices(false).iter().all(|(_, text)| text.is_empty()));
    }


    #[test]
    #[ignore = "writes pictures; needs CK_SHOTS_DIR and a graphics adapter"]
    #[allow(clippy::too_many_lines)]
    fn shots_of_make() {
        use ck_admin_core::{HubImage, HubStick};

        use crate::app::{IMAGES, MAKE, STICKS, WRITE};
        use crate::make::stick_job::Progress;
        use crate::shots::capture;

        let data = tempfile::tempdir().expect("folder");
        let ready = data.path().join("keeper-os-0.4.0.img");
        std::fs::write(&ready, b"x").expect("image");
        let older = data.path().join("keeper-os-0.3.2.img");
        std::fs::write(&older, b"x").expect("image");
        let setup = |forge: &mut crate::app::Forge, step: usize| {
            forge.state = AppState::load(Some(data.path().to_owned()));
            forge.state.set_base_path(Some(older.clone()));
            forge.state.set_base_path(Some(ready.clone()));
            forge.step = step;
            forge.hub.state =
                crate::side::hub_sign_in::State::SignedIn("admin@example.org".to_owned());
            let profile = forge.state.save_profile().expect("saved");
            let _ = profile;
            forge.make.write.base = Some(ready.clone());
            forge.make.write.profile = forge.state.profile_path.clone();
        };
        let hub_image = || -> HubImage {
            serde_json::from_str(
            r#"{"id":"i1","name":"Keeper OS","version":"0.4.1","profile":"standard","size":3200000000,"filename":"k.img.zst","url":"","sha256":""}"#,
        )
        .expect("image")
        };
        capture("make-image", 0.0, |forge| {
            setup(forge, MAKE);
            crate::shots::signed_in(forge, "");
            forge.make.email.clone_from(&forge.state.hub_email);
            forge.make.images.sample_hub(vec![hub_image()]);
        });
        capture("make-image-download", 0.0, |forge| {
            setup(forge, MAKE);
            crate::shots::signed_in(forge, "");
            forge.make.email.clone_from(&forge.state.hub_email);
            forge.make.images.sample_hub(vec![hub_image()]);
            forge
                .make
                .images
                .sample_download("i1", 1_344_000_000, 3_200_000_000);
        });
        capture("make-retire", 0.0, |forge| {
            let stick = |id: &str, team: &str, number: u32, writes: u32| -> HubStick {
                serde_json::from_str(&format!(
                    r#"{{"stick_id":"{id}","team":"{team}","site":"Hall A","machine_number":{number},
                        "hardware":{{"id":"0a0b0c0d","write_count":{writes}}}}}"#
                ))
                .expect("stick")
            };
            setup(forge, crate::app::RETIRE);
            crate::shots::signed_in(forge, "");
            forge.make.email.clone_from(&forge.state.hub_email);
            let sticks = &mut forge.make.sticks;
            sticks.previous = vec![stick("03c9f556", "Team Alpha", 7, 2)];
            sticks.others = Some(vec![
                stick("03c9f556", "Team Alpha", 7, 2),
                stick("a41be0d2", "Team Beta", 2, 1),
                stick("77d0c19b", "Team Gamma", 4, 1),
            ]);
            sticks.asking = Some("03c9f556".to_owned());
        });
        capture("make-image-build", 0.0, |forge| {
            setup(forge, IMAGES);
            crate::shots::signed_in(forge, "");
            forge.make.email.clone_from(&forge.state.hub_email);
            forge.make.images.sample_hub(vec![hub_image()]);
            forge.make.images.open_build();
            forge.make.images.sample_apps(
                &[
                    ("geany", "Geany", "Small text editor and IDE"),
                    ("codeblocks", "Code::Blocks", "C and C++ IDE"),
                    (
                        "idle-python3.12",
                        "Python 3 IDLE",
                        "Python shell and editor",
                    ),
                ],
                &["geany", "idle-python3.12", "htop"],
            );
        });
        let stick: HubStick = serde_json::from_str(
            r#"{"stick_id":"03c9f556","team":"Team Alpha","site":"Hall A","machine_number":7,
                "hardware":{"id":"0a0b0c0d","write_count":2}}"#,
        )
        .expect("stick");
        let disks = |forge: &mut crate::app::Forge, step: usize| {
            use write::tests::disk;
            setup(forge, step);
            let write = &mut forge.make.write;
            write.support.enrolment = Some(true);
            write.email = Some("admin@example.org".to_owned());
            write.disks = vec![
                disk(
                    3,
                    "Kingston DataTraveler",
                    "60A44C42",
                    29_800_000_000,
                    "USB",
                ),
                disk(5, "SanDisk Ultra", "4C5300012", 58_400_000_000, "USB"),
                disk(6, "Generic Flash Disk", "0001", 3_800_000_000, "USB"),
            ];
            write.size = 4_800_000_000;
            write.chosen = [3].into_iter().collect();
            write.earlier.insert(3, stick.clone());
            write.sample_listed();
        };
        capture("make-sticks", 0.0, |forge| disks(forge, STICKS));
        capture("make-erase-dialog", 0.0, |forge| {
            disks(forge, STICKS);
            forge.make.write.ask_erase();
        });
        capture("make-writing", 0.0, |forge| {
            disks(forge, WRITE);
            forge.make.write.sample_job(Progress {
                phase: "writing",
                done: 1_900_000_000,
                total: 4_800_000_000,
                checked: 800_000_000,
            });
        });
    }
}
