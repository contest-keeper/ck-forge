//! Pictures of the window, drawn without a screen, to compare with the earlier web window:
//! `CK_SHOTS_DIR=<folder> cargo test shots -- --ignored`; `CK_SHOTS_LANG=ro` draws them in Romanian.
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
    capture_then(name, setup, |harness, _| wheel(harness, scroll));
}

/// Like [`capture`], with `act` to click and scroll before the picture is taken.
pub fn capture_then(name: &str, setup: impl Fn(&mut Forge), act: impl Fn(&mut Harness<'_>, Theme)) {
    let Some(folder) = std::env::var_os("CK_SHOTS_DIR").map(PathBuf::from) else {
        #[allow(clippy::print_stdout)]
        {
            println!("skipped {name}: set CK_SHOTS_DIR to the folder for the pictures");
        }
        return;
    };
    std::fs::create_dir_all(&folder).expect("folder for the pictures");
    if let Some(code) = std::env::var_os("CK_SHOTS_LANG") {
        crate::i18n::set(&code.to_string_lossy());
    }
    for (theme, theme_name) in [(Theme::Modern, "modern"), (Theme::Classic, "classic")] {
        for (mode, mode_name) in [(Mode::Light, "light"), (Mode::Dark, "dark")] {
            let mut forge = Forge::sample();
            setup(&mut forge);
            // The setup may load a new state, whose language would not match the text.
            if let Some(code) = std::env::var_os("CK_SHOTS_LANG") {
                forge.state.set_language(&code.to_string_lossy());
            }
            // After the setup, which may load a whole new state that would drop the look.
            forge.state.set_theme(theme);
            forge.state.set_mode(mode);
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
            act(&mut harness, theme);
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

/// The Hub's files as the pictures show them.
fn sample_docs() -> Vec<ck_admin_core::LibraryDoc> {
    let doc = |id: &str, name: &str, file: &str, size: u64, languages: &[&str], text: &str| {
        ck_admin_core::LibraryDoc {
            id: id.to_owned(),
            name: name.to_owned(),
            filename: file.to_owned(),
            size,
            languages: languages.iter().map(|l| (*l).to_owned()).collect(),
            description: (!text.is_empty()).then(|| text.to_owned()),
        }
    };
    vec![
        doc(
            "start",
            "Start here: Keeper OS",
            "start.html",
            2000,
            &[],
            "Open files, the terminal, saving, submitting.",
        ),
        doc(
            "cpp",
            "C++",
            "cpp.pdf",
            1000,
            &["C++"],
            "Edit, compile with g++, run with input.",
        ),
        doc(
            "python",
            "Python",
            "python.pdf",
            1000,
            &["Python"],
            "Edit, run with python3, read input.",
        ),
        doc("java", "Java", "java.txt", 1000, &["Java"], ""),
        doc(
            "rules",
            "rules.pdf",
            "rules.pdf",
            212_000,
            &[],
            "Uploaded for ONI 2026.",
        ),
        doc(
            "tools",
            "Offline tools",
            "tools.tar.zst",
            4_000_000,
            &[],
            "",
        ),
    ]
}

/// A window that is signed in, with the Hub's files and the picks of `contest` as the Hub answered.
pub fn signed_in(forge: &mut Forge, contest: &str) {
    let email = "admin@example.org";
    forge.hub.state = crate::side::hub_sign_in::State::SignedIn(email.to_owned());
    forge.state.hub_email = Some(email.to_owned());
    forge
        .files
        .sample(email, contest, sample_docs(), &["start", "cpp", "rules"]);
    let round = ck_admin_core::HubRound {
        judge: "codeforces".to_owned(),
        round_id: 1985,
    };
    let finals = ck_admin_core::HubContest {
        name: "ONI 2026 \u{b7} Finals".to_owned(),
        rounds: vec![round],
        admin_password: None,
        starts_at: None,
        ends_at: None,
        notice_language: None,
        default_profile_id: None,
    };
    if !contest.is_empty() {
        forge.state.pick.contest =
            ck_admin_core::ContestChoice::from_hub(&finals).expect("contest");
    }
    forge.contest.sample_hub(email, vec![finals]);
    // The pages ask the Hub for these when empty; the shots have no vault session, so that would
    // print a "sign in" banner on a signed-in window.
    let image = serde_json::from_str(
        r#"{"id":"i1","name":"Keeper OS","version":"0.4.1","profile":"standard","size":3200000000,"filename":"k.img.zst","url":"","sha256":""}"#,
    )
    .expect("image");
    forge.make.images.sample_hub(vec![image]);
    // Else the page sees a new account, forgets the sample and asks the Hub again.
    forge.make.email = Some(email.to_owned());
}

/// The pages of the redesign, one picture each: `CK_SHOTS_DIR=<folder> cargo test shots_of_the_pages -- --ignored`
#[test]
#[ignore = "writes pictures; needs CK_SHOTS_DIR and a graphics adapter"]
fn shots_of_the_pages() {
    use crate::app::{
        ADD, CHECK, EDIT, FILES, IMAGES, PROFILE, PROFILES, RETIRE, SETTINGS, STICKS, WRITE,
    };
    use crate::contest::Tab;
    let data = tempfile::tempdir().expect("folder");
    for name in [
        "ONI 2026 \u{b7} Finals",
        "ONI 2026 \u{b7} Qualifier",
        "Regional 2026",
    ] {
        let mut profile = ck_admin_core::Profile::template();
        name.clone_into(&mut profile.name);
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
        ("check", CHECK),
        ("settings", SETTINGS),
    ];
    for (name, tab) in [
        ("general", Tab::General),
        ("network", Tab::Network),
        ("bookmarks", Tab::Bookmarks),
        ("recording", Tab::Recording),
        ("devices", Tab::Devices),
        ("advanced", Tab::Advanced),
    ] {
        capture(&format!("page-edit-{name}"), 0.0, |forge| {
            forge.state = crate::state::AppState::load(Some(data.path().to_owned()));
            forge.step = EDIT;
            forge.tab = tab;
            signed_in(forge, "ONI 2026 \u{b7} Finals");
            if let Some(profile) = &mut forge.state.profile {
                profile.settings.wifi = Some(ck_protocol::Wifi {
                    ssid: "ONI-Contest".to_owned(),
                    password: None,
                    security: None,
                    hidden: false,
                });
            }
        });
    }
    capture("page-settings-advanced", 0.0, |forge| {
        forge.state = crate::state::AppState::load(Some(data.path().to_owned()));
        forge.step = SETTINGS;
        forge.settings_advanced = true;
        signed_in(forge, "");
    });
    capture("page-upgrade", 0.0, |forge| {
        forge.state = crate::state::AppState::load(Some(data.path().to_owned()));
        signed_in(forge, "");
        let mut banner = crate::side::update_prompt::Banner::offering(false);
        banner.later();
        forge.update = banner;
    });
    capture_then(
        "page-account",
        |forge| {
            forge.state = crate::state::AppState::load(Some(data.path().to_owned()));
            forge.step = PROFILE;
            signed_in(forge, "");
        },
        |harness, theme| {
            use eframe::egui::accesskit::Role;
            use egui_kittest::kittest::Queryable;
            // Required in Modern; Classic draws no account button, so only it skips the lookup.
            if theme == Theme::Classic {
                #[allow(clippy::print_stdout)]
                {
                    println!("skipped the account click: Classic has no account button");
                }
            } else {
                harness
                    .get_by_role_and_label(
                        Role::Button,
                        &crate::i18n::trf("shell.account", &[("name", &"admin@example.org")]),
                    )
                    .click();
            }
            harness.run_steps(3);
        },
    );
    for (name, step) in pages {
        capture(&format!("page-{name}"), 0.0, |forge| {
            forge.state = crate::state::AppState::load(Some(data.path().to_owned()));
            forge.step = step;
            signed_in(forge, "ONI 2026 \u{b7} Finals");
        });
    }
}
