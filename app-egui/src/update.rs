//! Looks for a newer build when the window starts and offers to install it. A port of the Tauri
//! updater of `app/`: it reads the same kind of feed (`update.json`), checks the installer against
//! the same minisign key, and honours `min_version`: a copy older than that must update before it
//! can be used; any other update can be installed, put off, or skipped for good.
//!
//! On Windows the download is the installer, which is run; on macOS it is the disk image, which is
//! opened so the person can drag the new app over the old one.
//!
//! A download is never run or opened unless its signature checks out against the public key that was
//! built into this program. A build without a key (a development build) does not look for updates.

use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use base64::Engine;
use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::Deserialize;

/// The public key the installers are signed with: the text of the minisign `.pub` file, in base64,
/// as Tauri keeps it. Set when the release is built.
const PUBKEY: Option<&str> = option_env!("CK_UPDATE_PUBKEY");

/// Where the newest build is announced.
const FEED: &str = match option_env!("CK_UPDATE_FEED") {
    Some(feed) => feed,
    None => "https://github.com/contest-keeper/ck-forge/releases/latest/download/update.json",
};

/// The version of this build: the release workflow sets it, otherwise it is the crate's.
pub const VERSION: &str = match option_env!("CK_FORGE_VERSION") {
    Some(version) => version,
    None => env!("CARGO_PKG_VERSION"),
};

const RELEASES: &str = "https://github.com/contest-keeper/ck-forge/releases";

impl Available {
    /// The page that tells what is new: the release the installer is downloaded from. Previews are
    /// all published under the `dev` tag, so the version does not name it.
    pub fn notes_page(&self) -> String {
        let tag = self
            .url
            .strip_prefix(RELEASES)
            .and_then(|rest| rest.strip_prefix("/download/"))
            .and_then(|rest| rest.split_once('/'))
            .map(|(tag, _file)| tag)
            // The feed is not signed and this address is opened, so only a plain tag of our own
            // releases is taken over: `..` or `?` could lead the browser somewhere else.
            .filter(|tag| {
                !tag.starts_with('.')
                    && tag
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c))
                    && !tag.is_empty()
            });
        match tag {
            Some(tag) => format!("{RELEASES}/tag/{tag}"),
            None => RELEASES.to_owned(),
        }
    }
}

/// This system's key in the feed's `platforms` and the name its download is saved under. None for a
/// system that gets no updates this way.
fn target(os: &str) -> Option<(&'static str, &'static str)> {
    match os {
        "windows" => Some(("windows-x86_64", "keeper-forge-update-setup.exe")),
        "macos" => Some(("darwin-universal", "keeper-forge-update.dmg")),
        _ => None,
    }
}

/// No installer is larger than this, so a feed cannot make the window fill the disk.
const MAX_INSTALLER_BYTES: u64 = 300 * 1024 * 1024;
const MAX_FEED_BYTES: u64 = 1024 * 1024;

#[derive(Deserialize)]
struct Feed {
    version: String,
    min_version: Option<String>,
    platforms: HashMap<String, Platform>,
}

#[derive(Deserialize)]
struct Platform {
    /// The minisign signature file, in base64.
    signature: String,
    url: String,
}

/// A build that is newer than this one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Available {
    pub version: String,
    /// The key of the build in the feed's `platforms`: the signature names it too.
    platform: &'static str,
    url: String,
    signature: String,
    /// This build is older than the feed's `min_version`, so it must update.
    pub mandatory: bool,
}

/// Whether this program can check an update at all: only a build with the public key can.
pub fn enabled() -> bool {
    target(std::env::consts::OS).is_some() && PUBKEY.is_some()
}

/// Reads a feed: the newer build for the system `os`, or none when `current` is up to date or the
/// feed has no build for it. An unreadable feed is an error and is never mistaken for "up to date"
/// by the caller, which only shows it.
pub fn newer_in(feed: &str, current: &str, os: &str) -> Result<Option<Available>, String> {
    let feed: Feed = serde_json::from_str(feed)
        .map_err(|e| format!("The update feed could not be read: {e}"))?;
    let current = Version::parse(current)
        .map_err(|e| format!("The version number could not be read: {e}"))?;
    let newest = Version::parse(&feed.version)
        .map_err(|e| format!("The update feed could not be read: {e}"))?;
    if newest <= current {
        return Ok(None);
    }
    let Some((key, _)) = target(os) else {
        return Ok(None);
    };
    let Some(platform) = feed.platforms.get(key) else {
        return Ok(None);
    };
    // Only a secure address, so the installer cannot be swapped on the way. The signature is
    // checked as well, but nothing is downloaded over an open connection.
    if !platform.url.starts_with("https://") {
        return Err(
            "The update feed refers to an installer that is not at an HTTPS address.".to_owned(),
        );
    }
    Ok(Some(Available {
        version: feed.version,
        platform: key,
        url: platform.url.clone(),
        signature: platform.signature.clone(),
        mandatory: is_mandatory(&current, feed.min_version.as_deref()),
    }))
}

/// Only a build older than the feed's `min_version` is mandatory. A missing or unreadable value
/// never locks anyone out.
fn is_mandatory(current: &Version, minimum: Option<&str>) -> bool {
    minimum
        .and_then(|minimum| Version::parse(minimum).ok())
        .is_some_and(|minimum| *current < minimum)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        // Reject cross-scheme https:// -> http:// redirects as well as direct http:// requests.
        .https_only(true)
        .max_redirects(5)
        .timeout_global(Some(Duration::from_secs(900)))
        .build()
        .into()
}

/// Asks the feed whether there is a newer build than this one.
pub fn check() -> Result<Option<Available>, String> {
    let mut answer = agent()
        .get(FEED)
        .call()
        .map_err(|e| format!("The update feed could not be reached: {e}"))?;
    let text = answer
        .body_mut()
        .with_config()
        .limit(MAX_FEED_BYTES)
        .read_to_string()
        .map_err(|e| format!("The update feed could not be read: {e}"))?;
    newer_in(&text, VERSION, std::env::consts::OS)
}

/// What a signature says about the build it signed: the signed comment holds `version=` and
/// `platform=`, written by `tools/update-signer`.
fn signed_for(comment: &str, version: &str, platform: &str) -> bool {
    let word = |name: &str| {
        comment
            .split(' ')
            .find_map(|part| part.strip_prefix(name)?.strip_prefix('='))
    };
    word("version") == Some(version) && word("platform") == Some(platform)
}

/// Checks `data` against the signature of the feed with the key built into this program, and that
/// the signature was made for this `version` and `platform`. The feed itself is not signed, so
/// without that an old installer with a valid signature could be offered as a new version.
fn verify(
    data: &mut impl Read,
    pubkey_b64: &str,
    signature_b64: &str,
    version: &str,
    platform: &str,
) -> Result<(), String> {
    let decode = |text: &str| {
        base64::engine::general_purpose::STANDARD
            .decode(text.trim())
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
    };
    let key = decode(pubkey_b64)
        .and_then(|text| PublicKey::decode(&text).ok())
        .ok_or("The update key built into this program could not be read.")?;
    let signature = decode(signature_b64)
        .and_then(|text| Signature::decode(&text).ok())
        .ok_or("The signature of the update could not be read.")?;
    let mut verifier = key
        .verify_stream(&signature)
        .map_err(|_| "The update was not signed by Contest Keeper.".to_owned())?;
    let mut buffer = vec![0_u8; 1024 * 1024];
    loop {
        let count = data
            .read(&mut buffer)
            .map_err(|e| format!("The download could not be read: {e}"))?;
        if count == 0 {
            break;
        }
        verifier.update(&buffer[..count]);
    }
    verifier
        .finalize()
        .map_err(|_| "The download does not match its signature.".to_owned())?;
    if signed_for(signature.trusted_comment(), version, platform) {
        Ok(())
    } else {
        Err("The signature of the update is not for this version.".to_owned())
    }
}

/// Creates a private random folder under `folder` and opens `name` inside it with `create_new`
/// so a pre-planted file or symlink at a predictable path in `%TEMP%` cannot be overwritten.
fn create_installer_file(
    folder: &Path,
    name: &str,
) -> Result<(tempfile::TempDir, PathBuf, File), String> {
    std::fs::create_dir_all(folder).map_err(|e| format!("The folder could not be created: {e}"))?;
    let mut builder = tempfile::Builder::new();
    builder.prefix("ck-update-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    let staging = builder
        .tempdir_in(folder)
        .map_err(|e| format!("The folder could not be created: {e}"))?;
    let setup = staging.path().join(name);
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&setup)
        .map_err(|e| format!("The update could not be saved: {e}"))?;
    Ok((staging, setup, file))
}

/// Downloads the installer of `update` into a private unique folder under `folder`, checks it
/// against its signature and returns where it is. A download that does not check out is deleted.
/// `progress` gets the bytes done and the total (0 when not known).
pub fn download(
    update: &Available,
    folder: &Path,
    mut progress: impl FnMut(u64, u64),
) -> Result<PathBuf, String> {
    let pubkey = PUBKEY.ok_or("This build does not include an update key.")?;
    let answer = agent()
        .get(&update.url)
        .call()
        .map_err(|e| format!("The update could not be downloaded: {e}"))?;
    let total = answer.body().content_length().unwrap_or(0);
    if total > MAX_INSTALLER_BYTES {
        return Err("The update is larger than any installer should be.".to_owned());
    }
    let (_, name) =
        target(std::env::consts::OS).ok_or("Updates are not available for this system.")?;
    let (staging, setup, mut file) = create_installer_file(folder, name)?;
    let mut reader = answer
        .into_body()
        .into_reader()
        .take(MAX_INSTALLER_BYTES + 1);
    let mut buffer = vec![0_u8; 1024 * 1024];
    let mut done = 0_u64;
    loop {
        let count = reader
            .read(&mut buffer)
            .map_err(|e| format!("The download was interrupted: {e}"))?;
        if count == 0 {
            break;
        }
        done += count as u64;
        if done > MAX_INSTALLER_BYTES {
            return Err("The update is larger than any installer should be.".to_owned());
        }
        file.write_all(&buffer[..count])
            .map_err(|e| format!("The update could not be saved: {e}"))?;
        progress(done, total);
    }
    drop(file);
    let checked = File::open(&setup)
        .map_err(|e| format!("The update could not be read: {e}"))
        .and_then(|mut file| {
            verify(
                &mut file,
                pubkey,
                &update.signature,
                &update.version,
                update.platform,
            )
        });
    checked?;
    // Only a verified installer stays on disk; dropping `staging` before here deletes it.
    let _ = staging.keep();
    Ok(setup)
}

/// Starts the installation of the file `download` returned, which is the only file to give it: that
/// one was checked against its signature.
pub fn install(file: &Path) -> Result<(), String> {
    if cfg!(target_os = "macos") {
        open_image(file)
    } else {
        install_and_restart(file)
    }
}

/// Shows the disk image in Finder. The program does not replace itself.
fn open_image(image: &Path) -> Result<(), String> {
    let status = Command::new("/usr/bin/open")
        .arg(image)
        .status()
        .map_err(|e| format!("The disk image could not be opened: {e}"))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("The disk image could not be opened: {status}"))
    }
}

/// The PowerShell snippet that runs the installer and relaunches only if it succeeded.
const WINDOWS_INSTALL_SCRIPT: &str = "Start-Sleep -Seconds 2; \
    $installer = Start-Process -FilePath $env:CK_SETUP -ArgumentList '/S' -Verb RunAs -Wait -PassThru; \
    if ($installer -and $installer.ExitCode -eq 0) { Start-Process -FilePath $env:CK_APP }";

/// Runs the checked installer and starts the program again once it is done. The installer is per
/// machine, so it goes through the Windows permission prompt. This program must close right after:
/// the installer cannot replace a program that is running, so a helper waits a moment first.
fn install_and_restart(setup: &Path) -> Result<(), String> {
    let app = std::env::current_exe().map_err(|e| e.to_string())?;
    // The paths go in environment variables, so nothing here is part of the command text.
    let mut powershell = ck_writer::powershell_command();
    powershell
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            WINDOWS_INSTALL_SCRIPT,
        ])
        .env("CK_SETUP", setup)
        .env("CK_APP", app);
    ck_writer::without_console_window(&mut powershell)
        .spawn()
        .map_err(|e| format!("The installer could not be started: {e}"))?;
    Ok(())
}

/// The version the admin chose to skip, kept in the Forge folder.
pub fn skipped_version(folder: &Path) -> Option<String> {
    let text = std::fs::read_to_string(folder.join("skipped-update.txt")).ok()?;
    Some(text.trim().to_owned())
}

pub fn remember_skipped(folder: &Path, version: &str) -> Result<(), String> {
    std::fs::create_dir_all(folder).map_err(|e| e.to_string())?;
    std::fs::write(folder.join("skipped-update.txt"), version).map_err(|e| e.to_string())
}

/// Whether to tell the admin about `update`: a skipped version stays quiet, unless this build must
/// update anyway.
pub fn worth_offering(update: &Available, skipped: Option<&str>) -> bool {
    update.mandatory || skipped != Some(update.version.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn feed(version: &str, min: Option<&str>, url: &str) -> String {
        let min = min.map_or_else(String::new, |min| format!(r#""min_version": "{min}","#));
        format!(
            r#"{{"version":"{version}",{min}"platforms":{{"windows-x86_64":{{"signature":"c2ln","url":"{url}"}}}}}}"#
        )
    }

    const SETUP: &str =
        "https://github.com/contest-keeper/ck-forge/releases/download/dev/setup.exe";

    /// The feed as Windows reads it, whatever system runs the tests.
    fn newer_in(feed: &str, current: &str) -> Result<Option<Available>, String> {
        super::newer_in(feed, current, "windows")
    }

    #[test]
    fn each_system_takes_its_own_download_from_the_feed() {
        let text = r#"{"version":"9.0.0","platforms":{
            "windows-x86_64":{"signature":"w","url":"https://x/setup.exe"},
            "darwin-universal":{"signature":"m","url":"https://x/forge.dmg"}}}"#;
        for (os, url) in [
            ("windows", "https://x/setup.exe"),
            ("macos", "https://x/forge.dmg"),
        ] {
            let found = super::newer_in(text, "0.1.0", os)
                .expect("feed")
                .expect("newer");
            assert_eq!(found.url, url);
        }
        assert_eq!(super::newer_in(text, "0.1.0", "linux"), Ok(None));
        // `open` picks what to do by the name, so the disk image must keep its ending.
        let name = target("macos").expect("macOS").1;
        assert_eq!(Path::new(name).extension(), Some("dmg".as_ref()));
    }

    #[test]
    fn a_newer_build_is_found_and_the_same_or_older_one_is_not() {
        let found = newer_in(&feed("0.2.97", None, SETUP), "0.2.9")
            .expect("feed")
            .expect("newer");
        assert_eq!(found.version, "0.2.97");
        assert!(!found.mandatory);
        assert_eq!(newer_in(&feed("0.2.9", None, SETUP), "0.2.9"), Ok(None));
        assert_eq!(newer_in(&feed("0.1.0", None, SETUP), "0.2.9"), Ok(None));
    }

    #[test]
    fn a_build_older_than_the_minimum_must_update_and_a_bad_minimum_never_locks_anyone_out() {
        let old = "0.1.0";
        let mandatory = newer_in(&feed("0.3.0", Some("0.2.0"), SETUP), old)
            .unwrap()
            .unwrap();
        assert!(mandatory.mandatory);
        let optional = newer_in(&feed("0.3.0", Some("0.1.0"), SETUP), old)
            .unwrap()
            .unwrap();
        assert!(!optional.mandatory);
        let nonsense = newer_in(&feed("0.3.0", Some("soon"), SETUP), old)
            .unwrap()
            .unwrap();
        assert!(!nonsense.mandatory);
    }

    #[test]
    fn an_unreadable_feed_or_an_open_address_is_an_error_and_never_up_to_date() {
        assert!(newer_in("not json", "0.1.0").is_err());
        assert!(newer_in(&feed("later", None, SETUP), "0.1.0").is_err());
        assert!(
            newer_in(
                &feed("0.3.0", None, "http://example.org/setup.exe"),
                "0.1.0"
            )
            .is_err()
        );
    }

    #[test]
    fn a_feed_without_a_build_for_this_system_offers_nothing() {
        let text = r#"{"version":"9.0.0","platforms":{"linux-x86_64":{"signature":"x","url":"https://x"}}}"#;
        assert_eq!(newer_in(text, "0.1.0"), Ok(None));
    }

    #[test]
    fn the_feed_the_tauri_window_reads_is_understood() {
        // The shape `tools/make-update-manifest.sh` writes.
        let text = r#"{"version":"0.3.0","pub_date":"2026-11-26T10:00:00Z","min_version":"0.2.0",
            "platforms":{"windows-x86_64":{"signature":"c2ln",
            "url":"https://github.com/contest-keeper/ck-forge/releases/download/dev/keeper-forge-setup-x64.exe"}}}"#;
        let found = newer_in(text, "0.1.0").expect("feed").expect("newer");
        assert_eq!(found.version, "0.3.0");
        assert!(found.mandatory);
    }

    #[test]
    fn whats_new_opens_the_release_the_installer_comes_from() {
        let page = |url: &str| {
            newer_in(&feed("0.4.189", None, url), "0.1.0")
                .expect("feed")
                .expect("newer")
                .notes_page()
        };
        // A preview is published under `dev`, whatever its version says.
        assert_eq!(page(SETUP), format!("{RELEASES}/tag/dev"));
        assert_eq!(
            page(&format!("{RELEASES}/download/v0.4.0/setup.exe")),
            format!("{RELEASES}/tag/v0.4.0")
        );
        for odd in [
            "https://example.org/releases/download/dev/setup.exe".to_owned(),
            format!("{RELEASES}/download//setup.exe"),
            format!("{RELEASES}/download/../setup.exe"),
            format!("{RELEASES}/download/dev?x=/setup.exe"),
        ] {
            assert_eq!(page(&odd), RELEASES);
        }
    }

    #[test]
    fn a_skipped_version_stays_quiet_unless_the_update_is_mandatory() {
        let optional = newer_in(&feed("0.3.0", None, SETUP), "0.1.0")
            .unwrap()
            .unwrap();
        assert!(worth_offering(&optional, None));
        assert!(worth_offering(&optional, Some("0.2.0")));
        assert!(!worth_offering(&optional, Some("0.3.0")));
        let mandatory = newer_in(&feed("0.3.0", Some("0.3.0"), SETUP), "0.1.0")
            .unwrap()
            .unwrap();
        assert!(worth_offering(&mandatory, Some("0.3.0")));
    }

    #[test]
    fn the_skipped_version_is_remembered_in_the_folder() {
        let folder = tempfile::tempdir().expect("folder");
        assert_eq!(skipped_version(folder.path()), None);
        remember_skipped(folder.path(), "0.3.0").expect("remembered");
        assert_eq!(skipped_version(folder.path()).as_deref(), Some("0.3.0"));
    }

    /// A key pair, a signed installer and both of them wrapped in base64 the way Tauri keeps them.
    fn signed(data: &[u8]) -> (String, String) {
        signed_with(
            data,
            "ck-forge-update version=0.3.0 platform=windows-x86_64",
        )
    }

    fn signed_with(data: &[u8], comment: &str) -> (String, String) {
        let b64 = |text: String| base64::engine::general_purpose::STANDARD.encode(text);
        let pair = minisign::KeyPair::generate_unencrypted_keypair().expect("keys");
        let signature = minisign::sign(
            Some(&pair.pk),
            &pair.sk,
            std::io::Cursor::new(data),
            Some(comment),
            None,
        )
        .expect("signed");
        (
            b64(pair.pk.to_box().expect("pk").to_string()),
            b64(signature.to_string()),
        )
    }

    const WINDOWS: &str = "windows-x86_64";

    #[test]
    fn an_installer_runs_only_when_its_signature_checks_out_against_the_built_in_key() {
        let setup = b"installer bytes".to_vec();
        let (key, signature) = signed(&setup);
        let check = |data: &[u8], key: &str, signature: &str| {
            verify(&mut &*data, key, signature, "0.3.0", WINDOWS)
        };
        assert_eq!(check(&setup, &key, &signature), Ok(()));

        // Changed bytes, another key, and garbage all fail.
        let mut changed = setup.clone();
        changed[0] ^= 1;
        assert!(check(&changed, &key, &signature).is_err());
        let (other_key, _) = signed(&setup);
        assert!(check(&setup, &other_key, &signature).is_err());
        assert!(check(&setup, "!!", &signature).is_err());
        assert!(check(&setup, &key, "!!").is_err());
    }

    #[test]
    fn a_signature_made_for_another_version_or_system_is_refused() {
        // An old installer with a genuine signature, offered by an unsigned feed as version 9.
        let setup = b"installer bytes".to_vec();
        let (key, signature) = signed(&setup);
        let check = |version: &str, platform: &str| {
            verify(&mut setup.as_slice(), &key, &signature, version, platform)
        };
        assert_eq!(check("0.3.0", WINDOWS), Ok(()));
        assert!(check("9.0.0", WINDOWS).is_err());
        assert!(check("0.3.0", "darwin-universal").is_err());
        // A longer version that starts like the signed one is not the same version.
        assert!(check("0.3.0-rc1", WINDOWS).is_err());
        assert!(check("0.3", WINDOWS).is_err());

        // Signatures made before the comment existed carry minisign's own text, and are refused.
        let (key, plain) = signed_with(&setup, "timestamp:1 file:setup.exe");
        assert!(verify(&mut setup.as_slice(), &key, &plain, "0.3.0", WINDOWS).is_err());
    }

    #[test]
    fn the_update_agent_rejects_http_addresses() {
        let error = agent()
            .get("http://127.0.0.1:1/setup.exe")
            .call()
            .expect_err("http must be refused even on redirect");
        assert!(matches!(error, ureq::Error::RequireHttpsOnly(_)), "{error}");
    }

    #[test]
    fn the_installer_is_written_into_a_unique_folder_with_create_new_and_cleaned_up_on_drop() {
        let base = tempfile::tempdir().expect("base");
        let (staging, setup, file) =
            create_installer_file(base.path(), "setup.exe").expect("first");
        assert_ne!(setup, base.path().join("setup.exe"));
        assert!(setup.starts_with(staging.path()));
        // Creating again in the same staging folder fails because `create_new` refuses overwrites.
        let duplicate = OpenOptions::new().write(true).create_new(true).open(&setup);
        assert!(duplicate.is_err());
        drop(file);
        let dir_path = staging.path().to_path_buf();
        drop(staging);
        assert!(!setup.exists());
        assert!(!dir_path.exists());

        let (kept_dir, kept_setup, kept_file) =
            create_installer_file(base.path(), "setup.exe").expect("second");
        assert_ne!(kept_setup, setup);
        drop(kept_file);
        let kept_path = kept_dir.keep();
        assert!(kept_path.exists());
        assert!(kept_setup.exists());
    }

    #[test]
    fn the_windows_installer_script_checks_exit_status_before_relaunching() {
        assert!(WINDOWS_INSTALL_SCRIPT.contains("-PassThru"));
        assert!(WINDOWS_INSTALL_SCRIPT.contains(".ExitCode -eq 0"));
        let check_pos = WINDOWS_INSTALL_SCRIPT
            .find(".ExitCode -eq 0")
            .expect("exit check");
        let relaunch_pos = WINDOWS_INSTALL_SCRIPT
            .find("Start-Process -FilePath $env:CK_APP")
            .expect("relaunch");
        assert!(check_pos < relaunch_pos);
    }
}
