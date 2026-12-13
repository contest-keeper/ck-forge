//! Pictures of the window, drawn without a screen, to compare with the earlier web window:
//! `CK_SHOTS_DIR=<folder> cargo test shots -- --ignored`
//!
//! Each page's own file has an ignored test, with `shots` in its name, that prepares sample states
//! and calls [`capture`]. Nothing here reads the Forge folder or the credential vault.

use std::path::PathBuf;

use egui_kittest::Harness;

use crate::app::Forge;
use crate::theme::{Mode, Theme};

/// Writes `<name>-<theme>-<mode>.png` at 1100 by 756 for both looks, light and dark. `setup` puts
/// a sample window into the state to show; `scroll` is how far down the page is.
pub fn capture(name: &str, scroll: f32, setup: impl Fn(&mut Forge)) {
    capture_then(name, setup, |harness| wheel(harness, scroll));
}

/// Like [`capture`], with `act` to click and scroll before the picture is taken.
pub fn capture_then(name: &str, setup: impl Fn(&mut Forge), act: impl Fn(&mut Harness<'_>)) {
    let Some(folder) = std::env::var_os("CK_SHOTS_DIR").map(PathBuf::from) else {
        #[allow(clippy::print_stdout)]
        {
            println!("skipped {name}: set CK_SHOTS_DIR to the folder for the pictures");
        }
        return;
    };
    std::fs::create_dir_all(&folder).expect("folder for the pictures");
    for (theme, theme_name) in [(Theme::Modern, "modern")] {
        for (mode, mode_name) in [(Mode::Light, "light"), (Mode::Dark, "dark")] {
            let mut forge = Forge::sample();
            forge.state.set_theme(theme);
            forge.state.set_mode(mode);
            setup(&mut forge);
            let mut harness = Harness::builder()
                .with_size([1100.0, 756.0])
                .with_pixels_per_point(1.0)
                // Pictures only: the screens that are not rebuilt yet have fields without a name.
                .with_accessibility_check(false)
                .wgpu()
                .build_ui(|ui| {
                    // The harness leaves a margin around its ui; the window has none.
                    let window = ui.ctx().content_rect();
                    let builder = eframe::egui::UiBuilder::new().max_rect(window);
                    ui.scope_builder(builder, |ui| {
                        ui.set_clip_rect(window);
                        forge.draw(ui);
                    });
                });
            // A few frames: the fonts load and the panels find their sizes.
            harness.run_steps(4);
            act(&mut harness);
            let picture = harness.render().expect("render");
            picture
                .save(folder.join(format!("{name}-{theme_name}-{mode_name}.png")))
                .expect("save");
        }
    }
}

/// Turns the wheel over the page, `scroll` points down.
pub fn wheel(harness: &mut Harness<'_>, scroll: f32) {
    if scroll <= 0.0 {
        return;
    }
    harness.hover_at(eframe::egui::pos2(600.0, 400.0));
    harness.event(eframe::egui::Event::MouseWheel {
        unit: eframe::egui::MouseWheelUnit::Point,
        delta: eframe::egui::vec2(0.0, -scroll),
        phase: eframe::egui::TouchPhase::Move,
        source: eframe::egui::MouseWheelSource::Wheel,
        modifiers: eframe::egui::Modifiers::NONE,
    });
    // Scrolling is smoothed over several frames.
    harness.run_steps(60);
}

/// The pages of the redesign, one picture each: `CK_SHOTS_DIR=<folder> cargo test shots_of_the_pages -- --ignored`
#[test]
#[ignore = "writes pictures; needs CK_SHOTS_DIR and a graphics adapter"]
fn shots_of_the_pages() {
    use crate::app::{
        ADD, EDIT, FILES, IMAGES, PROFILE, PROFILES, RETIRE, SETTINGS, STICKS, WRITE,
    };
    use crate::contest::Tab;
    let data = tempfile::tempdir().expect("folder");
    for (name, site) in [
        ("ONI 2026 \u{b7} Finals", "Hall A"),
        ("ONI 2026 \u{b7} Qualifier", "Hall B"),
        ("Regional 2026", "Hall C"),
    ] {
        let mut profile = ck_admin_core::Profile::template();
        name.clone_into(&mut profile.name);
        site.clone_into(&mut profile.settings.site);
        crate::folder::save_in(data.path(), &profile, None).expect("save");
    }
    let pages = [
        ("profile", PROFILE),
        ("profiles", PROFILES),
        ("edit", EDIT),
        ("image", crate::app::MAKE),
        ("images", IMAGES),
        ("sticks", STICKS),
        ("write", WRITE),
        ("files", FILES),
        ("add", ADD),
        ("retire", RETIRE),
        ("settings", SETTINGS),
    ];
    for (name, tab) in [
        ("branding", Tab::Branding),
        ("network", Tab::Network),
        ("recording", Tab::Recording),
        ("advanced", Tab::Advanced),
    ] {
        capture(&format!("page-edit-{name}"), 0.0, |forge| {
            forge.state = crate::state::AppState::load(Some(data.path().to_owned()));
            forge.step = EDIT;
            forge.tab = tab;
        });
    }
    capture("page-upgrade", 0.0, |forge| {
        forge.state = crate::state::AppState::load(Some(data.path().to_owned()));
        forge.hub.state = crate::side::hub_sign_in::State::SignedIn("admin@example.org".to_owned());
        let mut banner = crate::side::update_prompt::Banner::offering(false);
        banner.later();
        forge.update = banner;
    });
    capture_then(
        "page-account",
        |forge| {
            forge.state = crate::state::AppState::load(Some(data.path().to_owned()));
            forge.step = PROFILE;
            forge.hub.state =
                crate::side::hub_sign_in::State::SignedIn("admin@example.org".to_owned());
        },
        |harness| {
            use eframe::egui::accesskit::Role;
            use egui_kittest::kittest::Queryable;
            harness
                .get_by_role_and_label(Role::Button, "Account: admin@example.org")
                .click();
            harness.run_steps(3);
        },
    );
    for (name, step) in pages {
        capture(&format!("page-{name}"), 0.0, |forge| {
            forge.state = crate::state::AppState::load(Some(data.path().to_owned()));
            forge.step = step;
            forge.hub.state =
                crate::side::hub_sign_in::State::SignedIn("admin@example.org".to_owned());
        });
    }
}
