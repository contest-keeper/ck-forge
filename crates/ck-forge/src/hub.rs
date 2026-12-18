//! `ck-forge hub`: the admin's session on the Hub, and what the window does with it.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use crate::cli::HubCommand;
use ck_admin_core::vault::{self, forget_ended};
use ck_admin_core::{Error, HUB_URL, HubImageStep, HubSession, Profile, retire_stick_credential};
use indicatif::{ProgressBar, ProgressStyle};

const SIGN_IN_WAIT: Duration = Duration::from_secs(600);
const POLL_EVERY: Duration = Duration::from_secs(2);

/// The session an earlier `hub sign-in` or the window saved, or a request to sign in.
fn session() -> Result<HubSession, Error> {
    vault::load().ok_or_else(|| {
        Error::Hub("Please sign in to the Hub first with `ck-forge hub sign-in`.".to_owned())
    })
}

fn hub_sign_in() -> Result<String, Error> {
    let pairing = ck_admin_core::start_pairing(HUB_URL)?;
    eprintln!(
        "Open {} in the browser, sign in and enter this code: {}",
        pairing.url, pairing.code
    );
    // Not being able to open the browser only means the admin opens the address above.
    let _ = open::that(&pairing.url);
    let session = ck_admin_core::wait_for_pairing(HUB_URL, &pairing, SIGN_IN_WAIT, POLL_EVERY)?;
    vault::save(&session);
    Ok(format!(
        "Signed in as {}
",
        session.email
    ))
}

fn hub_sign_out() -> String {
    if let Some(session) = vault::load() {
        ck_admin_core::sign_out(HUB_URL, &session);
    }
    vault::forget();
    "Signed out\n".to_owned()
}

fn hub_status() -> Result<String, Error> {
    let Some(session) = vault::load() else {
        return Ok("Not signed in\n".to_owned());
    };
    forget_ended(&session, ck_admin_core::list_profiles(HUB_URL, &session))?;
    Ok(format!("Signed in as {}\n", session.email))
}

/// Text the Hub sent, safe to print: control characters (a terminal reads them as commands, for
/// example to rewrite earlier lines) and bidirectional controls (they reorder what the admin
/// reads) become `?`.
pub(crate) fn plain(text: &str) -> String {
    text.chars()
        .map(|c| {
            let bidi = matches!(
                c,
                '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'
            );
            if c.is_control() || bidi { '?' } else { c }
        })
        .collect()
}

fn profile_line(id: &str, name: &str) -> String {
    format!("{}  {}", plain(id), plain(name))
}

fn image_line(id: &str, name: &str, version: &str, size: u64) -> String {
    format!(
        "{}  {}  {}  {} MB",
        plain(id),
        plain(name),
        plain(version),
        size / (1024 * 1024)
    )
}

fn hub_profiles() -> Result<String, Error> {
    let session = session()?;
    let profiles = forget_ended(&session, ck_admin_core::list_profiles(HUB_URL, &session))?;
    let mut text = String::new();
    for profile in profiles {
        let _ = writeln!(text, "{}", profile_line(&profile.id, &profile.name));
    }
    Ok(text)
}

fn hub_pull(id: &str, folder: &Path) -> Result<String, Error> {
    let session = session()?;
    let loaded = forget_ended(
        &session,
        ck_admin_core::load_hub_profile(HUB_URL, &session, id, folder),
    )?;
    Ok(format!("Saved {}\n", loaded.path.display()))
}

fn hub_push(file: &Path) -> Result<String, Error> {
    let session = session()?;
    let profile = Profile::load(file)?;
    let saved = forget_ended(
        &session,
        ck_admin_core::save_hub_profile(HUB_URL, &session, file, profile, None),
    )?;
    Ok(format!(
        "Saved {} to the Hub as {}\n",
        file.display(),
        saved.hub_id.unwrap_or_default()
    ))
}

fn format_hub_stick(stick: &ck_admin_core::HubStick) -> String {
    let mut parts: Vec<String> = [&stick.stick_id, &stick.team, &stick.site, &stick.contest]
        .into_iter()
        .map(|part| part.trim())
        .filter(|part| !part.is_empty())
        .map(plain)
        .collect();
    match (&stick.retired_at, stick.machine_number) {
        (Some(_), _) => parts.push("[retired]".to_owned()),
        (None, Some(number)) => parts.push(format!("machine {number}")),
        (None, None) => {}
    }
    parts.join("  ")
}

fn hub_sticks() -> Result<String, Error> {
    let session = session()?;
    let sticks = forget_ended(&session, ck_admin_core::list_sticks(HUB_URL, &session))?;
    let mut text = String::new();
    for stick in &sticks {
        let _ = writeln!(text, "{}", format_hub_stick(stick));
    }
    Ok(text)
}

fn hub_retire(id: &str) -> Result<String, Error> {
    let session = session()?;
    forget_ended(&session, retire_stick_credential(HUB_URL, &session, id))?;
    Ok(format!("Retired the key of {id}\n"))
}

fn hub_evidence(disk: &Path) -> Result<String, Error> {
    let session = session()?;
    let recovery = forget_ended(
        &session,
        ck_admin_core::recover_stick_evidence(HUB_URL, &session, disk),
    )?;
    let mut text = format!(
        "Stick {}: {} evidence file(s) are now on the Hub\n",
        plain(&recovery.stick_id),
        recovery.uploaded.len()
    );
    for name in &recovery.uploaded {
        let _ = writeln!(text, "  sent    {}", plain(name));
    }
    for (name, why) in &recovery.skipped {
        let _ = writeln!(text, "  skipped {}: {}", plain(name), plain(why));
    }
    if let Some(why) = &recovery.failed {
        let _ = writeln!(text, "  stopped: {}", plain(why));
    }
    Ok(text)
}

fn hub_images() -> Result<String, Error> {
    let session = session()?;
    let images = forget_ended(&session, ck_admin_core::list_hub_images(HUB_URL, &session))?;
    let mut text = String::new();
    for image in images {
        let _ = writeln!(
            text,
            "{}",
            image_line(&image.id, &image.name, &image.version, image.size)
        );
    }
    Ok(text)
}

fn hub_download(id: &str, out: &Path) -> Result<String, Error> {
    let session = session()?;
    let download = forget_ended(
        &session,
        ck_admin_core::prepare_hub_image_download(HUB_URL, &session, id),
    )?;
    let bar = ProgressBar::new(0);
    bar.set_style(
        ProgressStyle::with_template("{msg:12} {bar:40} {bytes}/{total_bytes}")
            .unwrap_or_else(|_| ProgressStyle::default_bar()),
    );
    // The command line is cancelled by ending the program.
    let cancel = std::sync::atomic::AtomicBool::new(false);
    ck_admin_core::download_hub_image(download, out, &cancel, |step, done, total| {
        bar.set_message(match step {
            HubImageStep::Download => "downloading",
            HubImageStep::Import => "importing",
        });
        bar.set_length(total);
        bar.set_position(done);
    })?;
    bar.finish_and_clear();
    Ok(format!(
        "Saved the base image to {}
",
        out.display()
    ))
}

pub(crate) fn run_hub(command: HubCommand) -> Result<String, Error> {
    match command {
        HubCommand::SignIn => hub_sign_in(),
        HubCommand::SignOut => Ok(hub_sign_out()),
        HubCommand::Status => hub_status(),
        HubCommand::Profiles => hub_profiles(),
        HubCommand::Pull { id, folder } => hub_pull(&id, &folder),
        HubCommand::Push { file } => hub_push(&file),
        HubCommand::Sticks => hub_sticks(),
        HubCommand::Retire { id } => hub_retire(&id),
        HubCommand::Evidence { disk } => hub_evidence(&disk),
        HubCommand::Images => hub_images(),
        HubCommand::Download { id, out } => hub_download(&id, &out),
    }
}

#[cfg(test)]
mod tests {
    use ck_admin_core::HubStick;

    use super::*;

    fn stick(id: &str) -> HubStick {
        serde_json::from_str(&format!(r#"{{"stick_id":"{id}"}}"#)).expect("stick")
    }

    #[test]
    fn hub_text_cannot_carry_terminal_commands_or_reorder_what_is_read() {
        assert_eq!(plain("Alpha team"), "Alpha team");
        assert_eq!(plain("\u{1b}[2Jgone\r\n"), "?[2Jgone??");
        assert_eq!(plain("a\u{202E}b\u{2066}c"), "a?b?c");
        let mut hostile = stick("abc123");
        hostile.team = "\u{1b}]0;title\u{7}".to_owned();
        assert!(!format_hub_stick(&hostile).chars().any(char::is_control));
        let bad = "\u{1b}[31m\u{202E}x";
        assert_eq!(profile_line(bad, bad), "?[31m?x  ?[31m?x");
        assert_eq!(
            image_line(bad, bad, bad, 3 << 20),
            "?[31m?x  ?[31m?x  ?[31m?x  3 MB"
        );
    }

    #[test]
    fn unactivated_stick_has_no_blank_field_gaps() {
        assert_eq!(format_hub_stick(&stick("abc123")), "abc123");

        let mut active = stick("def456");
        active.team = "Alpha".to_owned();
        active.site = "Hall A".to_owned();
        active.contest = "Finals".to_owned();
        active.machine_number = Some(3);
        assert_eq!(
            format_hub_stick(&active),
            "def456  Alpha  Hall A  Finals  machine 3"
        );

        active.retired_at = Some("2026-11-27".to_owned());
        assert_eq!(
            format_hub_stick(&active),
            "def456  Alpha  Hall A  Finals  [retired]"
        );
    }
}
