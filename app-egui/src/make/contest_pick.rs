//! The contest of a write, chosen in the first step. It is not part of a profile.

use ck_admin_core::{ContestChoice, HubContest};
use ck_protocol::Platform;
use eframe::egui::Ui;

use crate::i18n::{tr, trf};
use crate::kit;
use crate::state::WritePick;
use crate::widgets::{self, Input, Tone};

/// How wide a text box or list beside its label is.
const FIELD: f32 = 220.0;

const NOT_CHOSEN: usize = usize::MAX;

fn judge_name(platform: Option<Platform>) -> &'static str {
    match platform {
        Some(Platform::Vjudge) => "VJudge",
        Some(Platform::Codeforces) => "Codeforces",
        _ => tr("pick.other_platform"),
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
    kit::section_label(ui, tr("pick.contest"));
    ui.add_enabled_ui(idle, |ui| {
        kit::group(ui, |ui| match contests.filter(|list| !list.is_empty()) {
            Some(list) => from_hub(ui, &mut pick.contest, list),
            None => typed(ui, &mut pick.contest, contests.is_some()),
        });
    });
    pick.contest != before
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
        options.insert(0, (NOT_CHOSEN, tr("pick.choose_contest")));
    }
    let mut hint = String::new();
    if current.is_some() {
        hint = match choice.contest_id.as_str() {
            "" => tr("pick.no_round").to_owned(),
            id => trf(
                "pick.judge_round",
                &[("judge", &judge_name(choice.platform)), ("id", &id)],
            ),
        };
        if choice.admin_password_hash.is_some() {
            // Without this the organiser would not know the sticks have a password, or where it is.
            hint.push(' ');
            hint.push_str(tr("pick.stick_account"));
        }
    }
    kit::form_row(ui, tr("pick.contest"), &hint, |ui, id| {
        ui.scope(|ui| {
            ui.set_max_width(ui.available_width().min(FIELD));
            widgets::select(ui, "write-contest", &mut chosen, &options).labelled_by(id);
        });
    });
    if current.is_some()
        && let Some(warning) = choice.window_warning(time::OffsetDateTime::now_utc())
    {
        widgets::note(ui, Tone::Warn, &warning);
    }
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
        tr("pick.no_contests")
    } else {
        tr("pick.sign_in")
    };
    let before = (
        choice.name.clone(),
        choice.platform,
        choice.contest_id.clone(),
    );
    kit::form_row(ui, tr("pick.contest"), hint, |ui, id| {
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
        (Platform::Other, tr("pick.other_platform")),
    ];
    kit::form_row(
        ui,
        tr("pick.platform"),
        tr("pick.platform_hint"),
        |ui, id| {
            ui.scope(|ui| {
                ui.set_max_width(ui.available_width().min(FIELD));
                widgets::select(ui, "write-platform", &mut platform, &options).labelled_by(id);
            });
        },
    );
    choice.platform = Some(platform);
    if matches!(platform, Platform::Codeforces | Platform::Vjudge) {
        kit::separator(ui);
        let wrong = !choice.contest_id.chars().all(|c| c.is_ascii_digit());
        let error = wrong.then_some(tr("pick.digits_only"));
        kit::form_row_error(
            ui,
            tr("pick.round"),
            tr("pick.round_hint"),
            error,
            |ui, id| {
                Input::new(&mut choice.contest_id)
                    .invalid(wrong)
                    .width(ui.available_width().min(FIELD))
                    .show(ui)
                    .labelled_by(id);
            },
        );
    } else {
        choice.contest_id.clear();
    }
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

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use super::*;

    #[test]
    fn round_is_hidden_for_other_platform_and_shown_for_codeforces() {
        let mut pick = WritePick::default();
        pick.contest.platform = Some(Platform::Other);
        pick.contest.contest_id = "1985".to_owned();
        let mut harness = Harness::builder()
            .with_size([700.0, 400.0])
            .with_accessibility_check(false)
            .build_ui_state(
                |ui, pick: &mut WritePick| {
                    crate::theme::apply(ui.ctx(), crate::theme::Look::default());
                    contest(ui, pick, None, true);
                },
                pick,
            );
        harness.run_steps(2);
        assert!(harness.query_by_label("Round").is_none());
        assert_eq!(harness.state().contest.contest_id, "");

        harness.state_mut().contest.platform = Some(Platform::Codeforces);
        harness.run_steps(2);
        assert!(harness.query_by_label("Round").is_some());
    }
}
