//! The contest of a write, chosen in the first step, and its team and site, chosen on the page
//! "Sticks to write". They are not part of a profile: a stick gets them from here, the rest from
//! the profile.

use ck_admin_core::{ContestChoice, HubContest};
use ck_protocol::Platform;
use eframe::egui::Ui;

use crate::kit;
use crate::state::WritePick;
use crate::widgets::{self, Input};

/// How wide a text box or list beside its label is.
const FIELD: f32 = 220.0;

const NOT_CHOSEN: usize = usize::MAX;

fn judge_name(platform: Option<Platform>) -> &'static str {
    match platform {
        Some(Platform::Vjudge) => "VJudge",
        Some(Platform::Codeforces) => "Codeforces",
        _ => "Other",
    }
}

/// The Hub's contests as a list to choose from, or the name, judge and round typed by hand when
/// the admin is signed out or the Hub has none. True when the choice changed.
pub fn contest(
    ui: &mut Ui,
    pick: &mut WritePick,
    contests: Option<&[HubContest]>,
    idle: bool,
) -> bool {
    let before = pick.contest.clone();
    kit::section_label(ui, "Contest");
    ui.add_enabled_ui(idle, |ui| {
        kit::group(ui, |ui| match contests.filter(|list| !list.is_empty()) {
            Some(list) => from_hub(ui, &mut pick.contest, list),
            None => typed(ui, &mut pick.contest, contests.is_some()),
        });
    });
    pick.contest != before
}

/// Team and site of the sticks about to be written.
pub fn team_and_site(ui: &mut Ui, pick: &mut WritePick, idle: bool) {
    kit::section_label(ui, "Team and site");
    ui.add_enabled_ui(idle, |ui| {
        kit::group(ui, |ui| {
            for (label, hint, text) in [
                (
                    "Team",
                    "{team} in the computer name. Empty: default team.",
                    &mut pick.team,
                ),
                (
                    "Site",
                    "{site} in the computer name. Empty: default site.",
                    &mut pick.site,
                ),
            ] {
                kit::form_row(ui, label, hint, |ui, id| {
                    Input::new(text)
                        .width(ui.available_width().min(FIELD))
                        .show(ui)
                        .labelled_by(id)
                });
                if label == "Team" {
                    kit::separator(ui);
                }
            }
        });
    });
}

fn from_hub(ui: &mut Ui, choice: &mut ContestChoice, list: &[HubContest]) {
    let current = list.iter().position(|c| c.name == choice.name);
    let mut chosen = current.unwrap_or(NOT_CHOSEN);
    let mut options: Vec<(usize, &str)> = list
        .iter()
        .enumerate()
        .map(|(at, c)| (at, c.name.as_str()))
        .collect();
    if current.is_none() {
        options.insert(0, (NOT_CHOSEN, "Choose a contest"));
    }
    let mut hint = String::new();
    if current.is_some() {
        hint = match choice.contest_id.as_str() {
            "" => "No judge round.".to_owned(),
            id => format!("{}, contest {id}.", judge_name(choice.platform)),
        };
        if choice.admin_password_hash.is_some() {
            // Without this the organiser would not know the sticks have a password, or where it is.
            hint.push_str(" Stick account: admin. Password: Hub contest page.");
        }
    }
    kit::form_row(ui, "Contest", &hint, |ui, id| {
        ui.scope(|ui| {
            ui.set_max_width(ui.available_width().min(FIELD));
            widgets::select(ui, "write-contest", &mut chosen, &options).labelled_by(id);
        });
    });
    if chosen != NOT_CHOSEN && Some(chosen) != current {
        // Only the hash of the password is kept. When hashing fails the choice is not taken.
        match ContestChoice::from_hub(&list[chosen]) {
            Ok(picked) => *choice = picked,
            Err(error) => {
                widgets::hint(ui, &error.to_string());
            }
        }
    }
}

fn typed(ui: &mut Ui, choice: &mut ContestChoice, signed_in: bool) {
    let hint = if signed_in {
        "There are no contests on the Hub yet. Please add one on the Contests page of the Hub."
    } else {
        "Sign in to the Hub to select one of its contests."
    };
    let before = (
        choice.name.clone(),
        choice.platform,
        choice.contest_id.clone(),
    );
    kit::form_row(ui, "Contest", hint, |ui, id| {
        Input::new(&mut choice.name)
            .width(ui.available_width().min(FIELD))
            .show(ui)
            .labelled_by(id)
    });
    kit::separator(ui);
    let mut platform = choice.platform.unwrap_or(Platform::Other);
    let options = [
        (Platform::Codeforces, "Codeforces"),
        (Platform::Vjudge, "VJudge"),
        (Platform::Other, "Other"),
    ];
    kit::form_row(
        ui,
        "Platform",
        "Adds the judge as a bookmark and home page.",
        |ui, id| {
            ui.scope(|ui| {
                ui.set_max_width(ui.available_width().min(FIELD));
                widgets::select(ui, "write-platform", &mut platform, &options).labelled_by(id);
            });
        },
    );
    choice.platform = Some(platform);
    kit::separator(ui);
    let wrong = matches!(platform, Platform::Codeforces | Platform::Vjudge)
        && !choice.contest_id.chars().all(|c| c.is_ascii_digit());
    let error = wrong.then_some("Please enter digits only, for example 1985.");
    kit::form_row_error(
        ui,
        "Round",
        "The number of the judge's contest.",
        error,
        |ui, id| {
            Input::new(&mut choice.contest_id)
                .invalid(wrong)
                .width(ui.available_width().min(FIELD))
                .show(ui)
                .labelled_by(id);
        },
    );
    if before
        != (
            choice.name.clone(),
            choice.platform,
            choice.contest_id.clone(),
        )
    {
        // What came from a Hub contest is not this contest's any more.
        *choice = ContestChoice {
            name: choice.name.clone(),
            platform: choice.platform,
            contest_id: choice.contest_id.clone(),
            ..ContestChoice::default()
        };
    }
}
