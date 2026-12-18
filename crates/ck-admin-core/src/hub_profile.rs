use std::fs;
use std::path::{Path, PathBuf};

use crate::error::Error;
use crate::file::{folder_of, read_json};
use crate::hub::{
    HubProfile, HubSession, check_profile_id, fetch_profile, fetch_wifi_password, new_profile_id,
    request_profile, upload_profile,
};
use crate::profile::{ContestBookmark, Profile};
use crate::wallpaper::Wallpaper;
use ck_protocol::WifiPassword;

/// Where sticks report and where admins sign in. Every build from develop, a pull request or a
/// local checkout uses the develop Hub; only the release workflow sets `CK_HUB_URL` to the
/// production Hub when it compiles.
pub const HUB_URL: &str = match option_env!("CK_HUB_URL") {
    Some(url) => url,
    None => "https://hub.dev.contestkeeper.com",
};

const PROFILE_FILE: &str = "contest-profile.json";

/// A profile saved from the Hub, and the file it was saved to.
#[derive(Debug)]
pub struct LoadedProfile {
    pub profile: Profile,
    pub path: PathBuf,
}

/// Downloads a profile of the organization into `<folder>/<id>/`, with its wallpaper beside it, so
/// it opens like any saved profile.
///
/// # Errors
/// [`Error::Hub`] for an id or a wallpaper name that cannot be a file name, or any error of the
/// Hub request or of writing the files.
pub fn load_hub_profile(
    hub: &str,
    session: &HubSession,
    id: &str,
    folder: &Path,
) -> Result<LoadedProfile, Error> {
    // The id becomes a folder name, so it must not be able to leave `folder`.
    check_profile_id(id)?;
    let remote = fetch_profile(hub, session, id)?;
    let folder = folder.join(id);
    fs::create_dir_all(&folder).map_err(|e| {
        Error::io(
            format!("The folder {} could not be created", folder.display()),
            e,
        )
    })?;
    let path = folder.join(PROFILE_FILE);
    // The Hub does not keep the files, so the ones already added on this computer stay.
    // The old profile may no longer pass the checks, and its list must survive the overwrite: the
    // copies would stay behind with no way to add the same name again. So a file that cannot be
    // read is not overwritten.
    let files = read_json::<Profile>(&path)?
        .map(|old| old.files)
        .unwrap_or_default();
    let mut settings = remote.settings;
    if let Some(wallpaper) = &remote.wallpaper {
        // A name with a path in it would write outside the profile's folder.
        if wallpaper.name.is_empty()
            || wallpaper.name.contains(['/', '\\', ':'])
            || wallpaper.name == ".."
            // It would replace the profile. Windows ignores case and trailing dots and spaces.
            || wallpaper
                .name
                .trim_end_matches(['.', ' '])
                .eq_ignore_ascii_case(PROFILE_FILE)
        {
            return Err(Error::Hub(
                "The Hub provided a wallpaper name that is not a file name.".to_owned(),
            ));
        }
        settings.branding.wallpaper = Some(wallpaper.name.clone());
        let target = folder.join(&wallpaper.name);
        fs::write(&target, &wallpaper.bytes).map_err(|e| {
            Error::io(
                format!("The file {} could not be saved", target.display()),
                e,
            )
        })?;
    }
    let profile = Profile {
        name: remote.name,
        settings,
        hub_id: Some(id.to_owned()),
        stick_key_window: remote.stick_key_window,
        // The Hub keeps the settings, not what the form remembers about the bookmark.
        contest_bookmark: ContestBookmark::default(),
        files,
    };
    profile.save(&path)?;
    Ok(LoadedProfile { profile, path })
}

/// The profile as the Hub keeps it, for a look: nothing is written on this computer.
///
/// # Errors
/// An id that is not a profile id, or any error of the Hub request.
pub fn peek_hub_profile(hub: &str, session: &HubSession, id: &str) -> Result<Profile, Error> {
    check_profile_id(id)?;
    // A look needs no picture, and a picture that cannot be fetched must not hide the settings.
    let remote = request_profile(hub, session, id, false)?;
    Ok(Profile {
        name: remote.name,
        settings: remote.settings,
        hub_id: Some(id.to_owned()),
        stick_key_window: remote.stick_key_window,
        contest_bookmark: ContestBookmark::default(),
        files: Vec::default(),
    })
}

/// Saves the profile to the Hub, with its wallpaper, and remembers the Hub's id in the local file.
///
/// # Errors
/// Any error of the profile's checks, of reading its wallpaper, of the Hub request or of saving
/// the file.
///
/// `wifi_password` goes to the Hub with the profile, which keeps it encrypted, and never into the
/// saved file. Without one the Hub keeps the password it already holds for the same network.
pub fn save_hub_profile(
    hub: &str,
    session: &HubSession,
    path: &Path,
    mut profile: Profile,
    wifi_password: Option<&WifiPassword>,
) -> Result<Profile, Error> {
    profile.credential_scope()?;
    let id = profile.hub_id.clone().unwrap_or_else(new_profile_id);
    let wallpaper = Wallpaper::read(&profile.settings, folder_of(path))?;
    let mut upload = HubProfile {
        name: profile.name.clone(),
        settings: profile.settings.clone(),
        stick_key_window: profile.stick_key_window.clone(),
        wallpaper,
    };
    if let (Some(password), Some(wifi)) = (wifi_password, upload.settings.wifi.as_mut()) {
        wifi.password = Some(password.clone());
    }
    upload_profile(hub, session, &id, &upload)?;
    profile.hub_id = Some(id);
    profile.save(path)?;
    Ok(profile)
}

/// The Wi-Fi password to write for the network `ssid` of profile `id`. A typed password is kept in
/// the Hub (encrypted there) for the next time; without one, the Hub's is used. A password kept for
/// another network is never used.
///
/// # Errors
/// Any error of the Hub request. The caller may still write with the typed password.
pub fn sync_wifi_password(
    hub: &str,
    session: &HubSession,
    id: &str,
    ssid: &str,
    typed: Option<&WifiPassword>,
) -> Result<Option<WifiPassword>, Error> {
    let mut remote = fetch_profile(hub, session, id)?;
    let Some(wifi) = remote
        .settings
        .wifi
        .as_mut()
        .filter(|wifi| wifi.ssid == ssid)
    else {
        return Ok(typed.cloned());
    };
    match typed {
        Some(typed) => {
            if wifi.password.as_ref() != Some(typed) {
                wifi.password = Some(typed.clone());
                upload_profile(hub, session, id, &remote)?;
            }
            Ok(Some(typed.clone()))
        }
        // The profile read never carries the password; only its own admin route does.
        None => fetch_wifi_password(hub, session, id),
    }
}
