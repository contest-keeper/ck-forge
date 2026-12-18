//! What writing sticks does behind the window: one image for each stick, made here, then written
//! by `ck-forge stick write` started with administrator rights, which reports in a JSON file.
//!
//! The window itself never runs elevated. The helper is told only paths and disk numbers: the
//! Wi-Fi password is inside the images, never on its command line or in a file of its own.

use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use ck_admin_core::{
    EnrolmentBuild, Error as AdminError, HUB_URL, HardwareId, HubSession, Profile, Registry,
    SignSettings, StickDocs, StickFiles, Wallpaper, build_enrolment_image, default_cache,
    enrolment_config_sha256, fetch_data_recipient, folder_of, local_now, mint_enrolment_code,
    record_config_hash, record_stick_write, retire_stick_credential, sign_settings,
    sync_wifi_password, vault,
};
use ck_protocol::{StickId, WifiPassword};
use serde::Deserialize;

use crate::log::step;

/// What the job tells the window.
pub enum Event {
    /// How far the sticks are written and checked.
    Progress(Progress),
    /// The job ended: the SHA-256 of what was written and read back, or what went wrong.
    Done(Result<String, String>),
}

/// The phase that tells the size of the contest documents each stick carries.
pub const DOCUMENTS: &str = "documents";
/// The phase while the contest documents are downloaded from the Hub.
pub const DOCUMENTS_DOWNLOAD: &str = "documents-download";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Progress {
    /// `building`, `writing` or `checking`, or one of the documents phases.
    pub phase: &'static str,
    pub done: u64,
    pub total: u64,
    /// How far the stick is checked. The checking goes on while the writing does.
    pub checked: u64,
}

/// Where the sticks go and what is typed for this write only.
pub struct Request {
    pub base: PathBuf,
    pub profile: PathBuf,
    /// The disks to erase and write. Empty when writing to a file.
    pub disks: Vec<u32>,
    /// For each disk the admin confirmed: its number and `Disk::identity_token` as it was listed.
    /// The helper refuses a disk that has another token by then.
    pub confirmed: Vec<(u32, String)>,
    /// A file to write the first image to: a test without a stick, which needs no rights.
    pub to_file: Option<PathBuf>,
    pub allow_virtual: bool,
    /// The admin accepted a stick without contest documents when the Hub has no list for the contest.
    pub allow_no_docs: bool,
    /// The contest, team and site every stick of this write gets on top of the profile.
    pub pick: crate::state::WritePick,
}

/// A stick the job made: what the Hub is told about it once its write is finished.
struct MadeStick {
    id: StickId,
    /// The SHA-256 of the settings file on the stick.
    config_sha256: String,
    /// The disk it goes to, for a stick that already has its key.
    disk: Option<HardwareId>,
    /// Whether the Hub already knows this stick id (both pre-registered enrolment sticks and
    /// pushed legacy sticks must be cleaned up if the write fails or is cancelled).
    registered: bool,
}

/// The registry file that goes with a profile file.
fn registry_of(profile: &Path) -> PathBuf {
    folder_of(profile).join("ck-registry.json")
}

/// The id of each disk that is about to be written, in the order of `disks`. A disk whose id cannot
/// be read, or all of them when the list cannot be read, give none.
fn hardware_of(disks: &[u32]) -> Vec<Option<HardwareId>> {
    let Ok(listed) = ck_writer::list_disks() else {
        return Vec::new();
    };
    disks
        .iter()
        .map(|number| {
            listed
                .iter()
                .find(|disk| disk.number == *number)
                .and_then(HardwareId::of)
        })
        .collect()
}

/// Runs the whole write on the calling thread and sends its progress and its end. `cancel` is set
/// by the window when the admin cancels.
pub fn run(request: &Request, cancel: &AtomicBool, events: &Sender<Event>, repaint: &dyn Fn()) {
    step(&format!(
        "write: start; disks {:?}, to file {}",
        request.disks,
        request.to_file.is_some()
    ));
    let result = write_all(request, cancel, &|progress| {
        // The window may be gone by now; then nobody needs the answer.
        let _ = events.send(Event::Progress(progress));
        repaint();
    });
    match &result {
        Ok(hash) => step(&format!("write: finished, SHA-256 {hash}")),
        Err(why) => step(&format!("write: FAILED: {why}")),
    }
    let _ = events.send(Event::Done(result));
    repaint();
}

fn write_all(
    request: &Request,
    cancel: &AtomicBool,
    report: &dyn Fn(Progress),
) -> Result<String, String> {
    if request.to_file.is_none() && request.disks.is_empty() {
        return Err("Please choose a disk or a file to write to.".to_owned());
    }
    let session = vault::load();
    step(&format!(
        "write: signed in to the Hub: {}",
        session.is_some()
    ));
    // Every stick gets an image of its own, so every stick has its own identity. The images are
    // small (only the start of the base is copied) and are removed when the write ends.
    let work = work_folder()?;
    let mut made = Vec::new();
    let result = make_and_write(
        request,
        session.as_ref(),
        cancel,
        work.path(),
        report,
        &mut made,
    );
    drop(work);
    // What is left in `made` was not confirmed as written. The registry file is written when an
    // image is built, and every push sends the whole file. A stick whose write was cancelled or
    // failed does not exist, so it leaves the file first: it must never reach the Hub later as a
    // live stick.
    let Err(error) = &result else {
        return result;
    };
    let registry = registry_of(&request.profile);
    let mut problems = unregister(&made, |id| {
        Registry::remove(&registry, id)
            .map(|_| ())
            .map_err(|e| e.to_string())
    });
    // The Hub learns of a stick when its image is built, before anything is written, so it must not
    // keep it as a live stick either. A Hub that has no such stick has nothing to retire.
    if let Some(session) = session.as_ref() {
        let failed = retire_unwritten(&made, |id| {
            match retire_stick_credential(HUB_URL, session, id) {
                Ok(()) | Err(AdminError::NoSuchStick) => Ok(()),
                Err(e) => Err(e.to_string()),
            }
        });
        if !failed.is_empty() {
            problems.push(format!(
                "These sticks could not be retired on the Hub. Please retire them there: {}",
                failed.join(", ")
            ));
        }
    }
    if problems.is_empty() {
        result
    } else {
        Err(format!("{error}\n{}", problems.join("\n")))
    }
}

/// A new folder for the images and for the files the elevated helper and this window exchange
/// (progress, cancel). Its name is random, so no program can pre-plant files or links at a name it
/// computed beforehand, and on macOS only its owner may enter it (on Windows the temp folder is
/// already the user's own). A program that runs as the same user can still find and read it:
/// this keeps out other users and predictable paths, not a hostile process of the same user.
fn work_folder() -> Result<tempfile::TempDir, String> {
    let mut builder = tempfile::Builder::new();
    builder.prefix("ck-sticks-");
    // `tempfile` leaves the mode to the umask (0755), so it is given when the folder is made.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(std::fs::Permissions::from_mode(0o700));
    }
    builder
        .tempdir()
        .map_err(|e| format!("The work folder could not be created: {e}"))
}

/// Takes each stick out of the registry file. A failure does not stop the others; each one that could
/// not be removed is named, because it would reach the Hub with the next push.
fn unregister(
    made: &[MadeStick],
    mut remove: impl FnMut(&StickId) -> Result<(), String>,
) -> Vec<String> {
    let failed: Vec<String> = made
        .iter()
        .filter(|stick| remove(&stick.id).is_err())
        .map(|stick| stick.id.to_string())
        .collect();
    if failed.is_empty() {
        Vec::new()
    } else {
        vec![format!(
            "These sticks could not be removed from the registry file. Please delete them from it before the next push: {}",
            failed.join(", ")
        )]
    }
}

/// Retires each stick the Hub knows but that was not written. A failure does not stop the others;
/// the ids that could not be retired are returned so the window can say so.
fn retire_unwritten(
    made: &[MadeStick],
    mut retire: impl FnMut(&str) -> Result<(), String>,
) -> Vec<String> {
    let mut failed = Vec::new();
    for stick in made.iter().filter(|stick| stick.registered) {
        if retire(stick.id.as_str()).is_err() {
            failed.push(stick.id.to_string());
        }
    }
    failed
}

/// `made` gets each stick as soon as its image is built, so the caller can retire them if this fails.
/// After a write that partly failed, the sticks that were written are no longer in it.
fn make_and_write(
    request: &Request,
    session: Option<&HubSession>,
    cancel: &AtomicBool,
    work: &Path,
    report: &dyn Fn(Progress),
    made: &mut Vec<MadeStick>,
) -> Result<String, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED_BEFORE_WRITING.to_owned());
    }
    // Without a session the stick would get no organisation key (or a stale one): never build it.
    if session.is_none() {
        return Err(NOT_SIGNED_IN.to_owned());
    }
    let images = build_images(request, session, cancel, work, report, made)?;
    step(&format!("write: {} image(s) built", images.len()));
    // A cancel during the last image must not start the write either.
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED_BEFORE_WRITING.to_owned());
    }
    // A file needs no administrator rights, so it is written here: a test without a stick.
    if let Some(file) = &request.to_file {
        return write_to_file(&images[0], file, cancel, report);
    }
    let (finished, permission_given) = write_elevated(&images, work, request, cancel, report)?;
    settle(finished, permission_given, made, |written| {
        if let Some(session) = session {
            record_written(session, written);
        }
    })
}

/// What the end of the helper means for the sticks. `record` gets the ones that were written and
/// checked: all of them after a success, otherwise only those the helper's list of failed sticks
/// leaves out, so a refused permission prompt or a failed disk never counts. Those also leave
/// `made`, which keeps the sticks that must not stay.
fn settle(
    finished: Option<HelperState>,
    permission_given: bool,
    made: &mut Vec<MadeStick>,
    record: impl FnOnce(&[MadeStick]),
) -> Result<String, String> {
    let failed = finished
        .as_ref()
        .map_or_else(Vec::new, |state| state.failed.clone());
    let result = outcome(finished, permission_given);
    if result.is_ok() {
        record(made);
        return result;
    }
    // No list means the helper stopped as a whole (refused, cancelled, died), and a position that
    // no stick has means the list cannot be believed: then none can be trusted.
    if failed.is_empty() || failed.iter().any(|&index| index >= made.len()) {
        return result;
    }
    let mut written = Vec::new();
    let mut unwritten = Vec::new();
    for (index, stick) in made.drain(..).enumerate() {
        if failed.contains(&index) {
            unwritten.push(stick);
        } else {
            written.push(stick);
        }
    }
    *made = unwritten;
    record(&written);
    result
}

/// Builds one image per stick in `work`.
fn build_images(
    request: &Request,
    session: Option<&HubSession>,
    cancel: &AtomicBool,
    work: &Path,
    report: &dyn Fn(Progress),
    made: &mut Vec<MadeStick>,
) -> Result<Vec<PathBuf>, String> {
    let hardware = if request.to_file.is_some() {
        Vec::new()
    } else {
        hardware_of(&request.disks)
    };
    each_image(
        request,
        session,
        cancel,
        work,
        report,
        |index, settings, image| {
            let docs = settings.docs.total_bytes();
            if index == 0 && docs > 0 {
                report(Progress {
                    phase: DOCUMENTS,
                    done: docs,
                    total: docs,
                    checked: 0,
                });
            }
            let disk = hardware.get(index).and_then(Option::as_ref);
            let stick = build_stick(request, session, settings, image, disk, cancel, report)?;
            made.push(stick);
            Ok(())
        },
    )
}

/// Takes the Wi-Fi password the Network tab saved in the Hub for this profile, so the admin types it
/// once. A Hub that cannot be asked stops the write.
fn keep_wifi_password_in_hub(
    session: Option<&HubSession>,
    profile: &mut Profile,
) -> Result<(), String> {
    let found = match (
        session,
        profile.hub_id.as_deref(),
        profile.settings.wifi.as_ref(),
    ) {
        // An open network gets no password, whatever the Hub still holds from before.
        (Some(session), Some(id), Some(wifi))
            if wifi.security != Some(ck_protocol::WifiSecurity::Open) =>
        {
            sync_wifi_password(HUB_URL, session, id, &wifi.ssid, None)
        }
        _ => Ok(None),
    };
    take_hub_password(profile, found)
}

/// Puts the Hub's answer in the profile snapshot the sticks are made from.
fn take_hub_password(
    profile: &mut Profile,
    found: Result<Option<WifiPassword>, impl std::fmt::Display>,
) -> Result<(), String> {
    match found {
        Ok(password) => {
            profile.set_wifi_password(password);
            Ok(())
        }
        // Writing on would make sticks for an open network that never connects.
        Err(e) => Err(format!(
            "The Wi-Fi password could not be read from the Hub: {e}"
        )),
    }
}

/// A secured network without a password would be written as an open one, which never connects, and
/// nobody would be told. The Hub may hold no password for it, or may not have been reached.
fn check_wifi_password(profile: &Profile) -> Result<(), String> {
    match &profile.settings.wifi {
        Some(wifi)
            if wifi.password.is_none()
                && wifi.security != Some(ck_protocol::WifiSecurity::Open) =>
        {
            Err(format!(
                "No Wi-Fi password is saved for \u{201c}{}\u{201d}. Sign in to the Hub, then on the Network tab select Change, enter the password and save the profile.",
                wifi.ssid
            ))
        }
        _ => Ok(()),
    }
}

/// What every stick of one write gets from the saved profile.
struct Snapshot {
    profile: Profile,
    wallpaper: Option<Wallpaper>,
    /// The profile's files for the Desktop and Documents, read and hashed once for every stick.
    files: StickFiles,
    docs: StickDocs,
}

/// Calls `build` for each stick image of the write. The profile is read once, so a profile saved
/// while the write runs cannot give the later sticks other settings than the first.
fn each_image(
    request: &Request,
    session: Option<&HubSession>,
    cancel: &AtomicBool,
    work: &Path,
    report: &dyn Fn(Progress),
    mut build: impl FnMut(usize, &Snapshot, &Path) -> Result<(), String>,
) -> Result<Vec<PathBuf>, String> {
    let mut snapshot = None;
    let mut images = Vec::new();
    for index in 0..request.disks.len().max(1) {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED_BEFORE_WRITING.to_owned());
        }
        if snapshot.is_none() {
            let profile = Profile::load(&request.profile).map_err(|e| e.to_string())?;
            // The chosen contest wins over any a profile saved before the split still holds.
            let profile = profile.for_contest(
                &request.pick.contest,
                &request.pick.team,
                &request.pick.site,
            );
            step(&format!(
                "image: profile {} loaded",
                request.profile.display()
            ));
            let wallpaper = Wallpaper::read(&profile.stick_settings(), folder_of(&request.profile))
                .map_err(|e| e.to_string())?;
            let mut profile = profile;
            // Before anything is built or minted: an image that cannot carry the files stops here.
            let wallpaper_bytes = wallpaper.as_ref().map_or(0, |w| w.bytes.len() as u64);
            let files = StickFiles::prepare(
                &request.profile,
                &mut profile,
                &request.base,
                wallpaper_bytes,
            )
            .map_err(|e| e.to_string())?;
            log_files(&files);
            let docs = if let Some(session) = session {
                let mut last_step = 0;
                step(
                    "image: fetching the data recipient and the contest documents (a first download can take minutes)",
                );
                // The cheap lookup first: a refused recipient must not come after a long download.
                profile.settings.data_recipient =
                    vault::forget_ended(session, fetch_data_recipient(HUB_URL, session))
                        .map_err(|e| e.to_string())?;
                vault::forget_ended(
                    session,
                    StickDocs::prepare(
                        HUB_URL,
                        session,
                        &mut profile,
                        &request.base,
                        wallpaper_bytes,
                        &default_cache().join("docs"),
                        cancel,
                        request.allow_no_docs,
                        &mut |done, total| {
                            // The progress line moves in steps, not once per read.
                            let step = done / DOWNLOAD_STEP;
                            if done == total || step > last_step {
                                last_step = step;
                                report(Progress {
                                    phase: DOCUMENTS_DOWNLOAD,
                                    done,
                                    total,
                                    checked: 0,
                                });
                            }
                        },
                    ),
                )
                .map_err(|e| e.to_string())?
            } else {
                // Without a Hub session nothing is signed, so a recipient the profile may hold is
                // not the organisation's current one: never write it.
                if profile.settings.data_recipient.take().is_some() {
                    step(
                        "image: not signed in to the Hub, the profile's data recipient is dropped",
                    );
                }
                StickDocs::default()
            };
            keep_wifi_password_in_hub(session, &mut profile)?;
            check_wifi_password(&profile)?;
            snapshot = Some(Snapshot {
                profile,
                wallpaper,
                files,
                docs,
            });
        }
        let image = work.join(format!("stick-{}.img", index + 1));
        step(&format!(
            "image: building stick {} of {}",
            index + 1,
            request.disks.len().max(1)
        ));
        if let Some(snapshot) = &snapshot {
            build(index, snapshot, &image)?;
        }
        images.push(image);
    }
    Ok(images)
}

/// Download progress is reported once per this many bytes.
const DOWNLOAD_STEP: u64 = 1024 * 1024;

const NOT_SIGNED_IN: &str =
    "Please sign in to the Hub so the stick gets the organisation's encryption key.";
const CANCELLED_BEFORE_WRITING: &str = "The write was cancelled. Nothing was written.";

/// Has the Hub sign the settings of an image, when signed in, and logs how that went.
fn sign_logged(session: Option<&HubSession>, bytes: &[u8]) -> Result<String, AdminError> {
    let signed = session.map_or(Ok(String::new()), |s| sign_settings(HUB_URL, s, bytes));
    match &signed {
        Ok(_) => step(&format!(
            "image: settings signed by the Hub: {}",
            session.is_some()
        )),
        Err(e) => step(&format!("image: the Hub did not sign the settings: {e}")),
    }
    signed
}

/// The names, sizes and checksums of the files that go on the sticks. Contents are never logged.
fn log_files(files: &StickFiles) {
    for file in files.entries() {
        step(&format!(
            "image: file {} to {}, {} bytes, sha256 {}",
            file.name,
            file.target.folder().unwrap_or("Docs"),
            file.size,
            file.sha256
        ));
    }
}

/// The Wi-Fi name and whether a password is set, never the password: a wrong or missing one is the
/// usual reason a stick never joins the network.
fn log_wifi(profile: &Profile) {
    match &profile.settings.wifi {
        Some(wifi) => step(&format!(
            "image: wifi network {:?}, password set {}",
            wifi.ssid,
            wifi.password.is_some()
        )),
        None => step("image: no wifi network in the profile, so the stick gets none"),
    }
}

fn build_enrolment_stick(
    options: &EnrolmentBuild<'_>,
    session: &HubSession,
    hardware: Option<&HardwareId>,
    progress: impl FnMut(u64, u64),
) -> Result<MadeStick, String> {
    let mut minted_id: Option<StickId> = None;
    let config = match build_enrolment_image(
        options,
        |stick_id, settings, machine_number, scope| {
            // Record before sending so truncated HTTP 201 responses still attempt cleanup;
            // `NoSuchStick` is ignored if nothing was created on the Hub.
            minted_id = Some(stick_id.clone());
            mint_enrolment_code(
                HUB_URL,
                session,
                stick_id,
                settings,
                machine_number,
                scope,
                hardware,
            )
            .inspect(|_| {
                step("image: enrolment code minted by the Hub");
            })
            .inspect_err(|e| {
                step(&format!("image: the Hub refused an enrolment code: {e}"));
            })
            .map(|minted| minted.code)
        },
        progress,
    ) {
        Ok(config) => config,
        Err(error) => {
            return Err(retire_minted_stick(minted_id.as_ref(), &error, |id| {
                retire_stick_credential(HUB_URL, session, id)
            }));
        }
    };
    step(&format!(
        "image: enrolment image built for stick {}",
        config.stick_id
    ));
    Ok(MadeStick {
        config_sha256: enrolment_config_sha256(&config),
        id: config.stick_id,
        disk: None,
        registered: true,
    })
}

/// Retires a pre-registered stick right away when minting succeeded before image creation failed,
/// so no unactivated stick is left behind on the Hub.
fn retire_minted_stick(
    minted_id: Option<&StickId>,
    error: &AdminError,
    retire: impl FnOnce(&str) -> Result<(), AdminError>,
) -> String {
    let message = error.to_string();
    let Some(id) = minted_id else {
        return message;
    };
    match retire(id.as_str()) {
        Ok(()) | Err(AdminError::NoSuchStick) => {
            step(&format!(
                "image: retired unactivated stick {id} after image build failure"
            ));
            message
        }
        Err(retire_err) => {
            step(&format!(
                "image: could not retire unactivated stick {id} after image build failure: {retire_err}"
            ));
            format!(
                "{message}\nStick {id} could not be retired on the Hub. Please retire it there: {retire_err}"
            )
        }
    }
}

/// Makes one stick image. First-boot enrolment keeps the signing key on the stick from birth.
/// `hardware` is the disk the image goes to, when it is known, so the Hub can count rewrites.
/// The profile as it goes onto a stick. Every stick gets the Hub address, also one written while
/// signed out: without it the stick would stay silent even after it was added to the Hub. The
/// address in the profile file is not used.
fn stick_profile(profile: &Profile) -> Profile {
    let mut profile = profile.clone();
    HUB_URL.clone_into(&mut profile.settings.api.url);
    profile
}

fn build_stick(
    request: &Request,
    session: Option<&HubSession>,
    snapshot: &Snapshot,
    out: &Path,
    hardware: Option<&HardwareId>,
    cancel: &AtomicBool,
    report: &dyn Fn(Progress),
) -> Result<MadeStick, String> {
    let made = build_stick_image(request, session, snapshot, out, hardware, report)?;
    if let Err(error) = snapshot
        .files
        .write_to(out)
        .and_then(|()| snapshot.docs.write_to(out, cancel))
    {
        // The settings list files that are not on the stick: it must not be written.
        step(&format!(
            "image: the files could not be put on the image: {error}"
        ));
        ck_writer::thin::remove(out);
        return Err(match session {
            Some(session) => retire_minted_stick(Some(&made.id), &error, |id| {
                retire_stick_credential(HUB_URL, session, id)
            }),
            // Enrolment needs the sign-in, so the stick cannot have been made without one.
            None => error.to_string(),
        });
    }
    Ok(made)
}

fn build_stick_image(
    request: &Request,
    session: Option<&HubSession>,
    snapshot: &Snapshot,
    out: &Path,
    hardware: Option<&HardwareId>,
    report: &dyn Fn(Progress),
) -> Result<MadeStick, String> {
    let profile = stick_profile(&snapshot.profile);
    // The password of the snapshot already holds the typed one, or the one the Hub kept.
    log_wifi(&profile);
    let wallpaper = snapshot.wallpaper.as_ref();
    let registry = registry_of(&request.profile);
    let now = local_now();
    let mut last = Instant::now();
    let progress = |done, total| {
        // Four updates a second at most, but the end is always sent.
        if done == total || last.elapsed() >= Duration::from_millis(250) {
            last = Instant::now();
            report(Progress {
                phase: "building",
                done,
                total,
                checked: 0,
            });
        }
    };
    // An image that only accepts settings the Hub signed gets them signed, by the signed-in admin.
    let signer = |bytes: &[u8]| sign_logged(session, bytes);
    let sign: Option<SignSettings<'_>> = session.map(|_| &signer as SignSettings<'_>);
    // A stick whose settings file holds its secret would let anyone with the stick read it, so
    // Forge only writes sticks that get their credential from the Hub at first boot.
    let Some(session) = session else {
        return Err(
            "Please sign in to the Hub: sticks are enrolled with it at first boot.".to_owned(),
        );
    };
    step("image: first-boot enrolment");
    let options = EnrolmentBuild {
        base: &request.base,
        out,
        profile: &profile,
        wallpaper,
        registry: &registry,
        now,
        sign,
    };
    build_enrolment_stick(&options, session, hardware, progress)
}

/// Tells the Hub the settings hash of each stick written, and which disk the sticks that already
/// had their key were written to. Not telling the Hub never changes what was written: that stick
/// is then only not checked, or not counted as rewritten.
fn record_written(session: &HubSession, written: &[MadeStick]) {
    for stick in written {
        match record_config_hash(HUB_URL, session, &stick.id, &stick.config_sha256) {
            Ok(()) => step(&format!("hub: settings hash recorded for {}", stick.id)),
            Err(e) => step(&format!(
                "hub: settings hash NOT recorded for {}: {e}",
                stick.id
            )),
        }
        if let Some(disk) = &stick.disk {
            match record_stick_write(HUB_URL, session, &stick.id, disk) {
                Ok(()) => step(&format!("hub: write recorded for {}", stick.id)),
                Err(e) => step(&format!("hub: write NOT recorded for {}: {e}", stick.id)),
            }
        }
    }
}

fn write_to_file(
    image: &Path,
    file: &Path,
    cancel: &AtomicBool,
    report: &dyn Fn(Progress),
) -> Result<String, String> {
    let mut last = Instant::now();
    // How far the file is written and how far it is checked, which go on together.
    let (mut written, mut checked) = (0_u64, 0_u64);
    let cancelled = || cancel.load(Ordering::Relaxed);
    ck_writer::write_image_cancellable(image, file, &cancelled, |phase, done, total| {
        match phase {
            ck_writer::Phase::Writing => written = done,
            ck_writer::Phase::Verifying => checked = done,
        }
        if done != total && last.elapsed() < Duration::from_millis(250) {
            return;
        }
        last = Instant::now();
        report(Progress {
            phase: if written < total {
                "writing"
            } else {
                "checking"
            },
            done: written,
            total,
            checked,
        });
    })
    .map_err(|e| match e {
        ck_writer::Error::Cancelled => {
            "The write was cancelled. The file is only partly written.".to_owned()
        }
        other => other.to_string(),
    })
}

/// What the helper writes in its progress file.
#[derive(Debug, Deserialize)]
pub struct HelperState {
    state: String,
    #[serde(default)]
    done: u64,
    #[serde(default)]
    checked: u64,
    #[serde(default)]
    total: u64,
    sha256: Option<String>,
    message: Option<String>,
    /// Which sticks (by position) the helper could not write. Empty when it stopped before or
    /// without saying, so none can be trusted.
    #[serde(default)]
    failed: Vec<usize>,
}

fn read_state(file: &Path) -> Option<HelperState> {
    serde_json::from_slice(&std::fs::read(file).ok()?).ok()
}

/// The progress the helper reported, when it has started to write.
fn progress_of(state: &HelperState) -> Option<Progress> {
    (state.total > 0).then_some(Progress {
        phase: if state.state == "checking" {
            "checking"
        } else {
            "writing"
        },
        done: state.done,
        total: state.total,
        checked: state.checked,
    })
}

/// What the end of the helper means: the hash when everything was written and checked. Anything
/// else is a failure, and a stick whose write did not finish must never be used.
/// What the helper said, and on macOS what to do when the system refused it. The administrator
/// password does not give access to a disk there: the program that asked also needs the permission
/// "Full Disk Access", so the helper stops with "Operation not permitted" (os error 1).
pub(super) fn explain(why: String, macos: bool) -> String {
    if macos && (why.contains("Operation not permitted") || why.contains("(os error 1)")) {
        return format!(
            "{why}\n\nmacOS blocked the write to the stick, although the password was accepted. \
             Open System Settings > Privacy & Security > Full Disk Access, switch on Keeper Forge \
             (add it with + when it is not listed), quit Keeper Forge, open it again and write again."
        );
    }
    why
}

fn outcome(finished: Option<HelperState>, permission_given: bool) -> Result<String, String> {
    match finished {
        Some(HelperState {
            state,
            sha256: Some(hash),
            ..
        }) if state == "done" => Ok(hash),
        Some(HelperState { state, .. }) if state == "cancelled" => Err(
            "The write was cancelled. The stick is only partly written and must be written again."
                .to_owned(),
        ),
        Some(HelperState {
            message: Some(why), ..
        }) => Err(explain(why, cfg!(target_os = "macos"))),
        _ if !permission_given => {
            Err("Administrator permission was refused, so nothing was written.".to_owned())
        }
        _ => Err(
            "The writer stopped without giving a reason. Nothing on the stick can be relied upon."
                .to_owned(),
        ),
    }
}

/// Puts a path in quotes for the argument string of `Start-Process`. The helper runs with
/// administrator rights, so a path that could break out of its quotes is refused.
pub(super) fn quote(path: &Path) -> Result<String, String> {
    let text = path.display().to_string();
    if text.contains('"') || text.ends_with('\\') {
        return Err(format!("{text} cannot be used as a file name here."));
    }
    Ok(format!("\"{text}\""))
}

/// The arguments of `ck-forge stick write`. Only paths and disk numbers: the images hold the
/// settings, so the Wi-Fi password is never part of the command line.
fn elevated_arguments(
    images: &[PathBuf],
    disks: &[u32],
    confirmed: &[(u32, String)],
    allow_virtual: bool,
    progress_file: &Path,
    cancel_file: &Path,
) -> Result<Vec<String>, String> {
    write_arguments(
        quote,
        images,
        disks,
        confirmed,
        allow_virtual,
        progress_file,
        cancel_file,
    )
}

/// The arguments with each path written by `path_text`: in quotes for the Windows argument string,
/// as it is for a shell that quotes every word itself.
fn write_arguments(
    path_text: impl Fn(&Path) -> Result<String, String>,
    images: &[PathBuf],
    disks: &[u32],
    confirmed: &[(u32, String)],
    allow_virtual: bool,
    progress_file: &Path,
    cancel_file: &Path,
) -> Result<Vec<String>, String> {
    let mut arguments = vec!["stick".to_owned(), "write".to_owned()];
    for image in images {
        arguments.push(path_text(image)?);
    }
    arguments.extend([
        "--yes".to_owned(),
        "--progress-file".to_owned(),
        path_text(progress_file)?,
        "--cancel-file".to_owned(),
        path_text(cancel_file)?,
    ]);
    for disk in disks {
        arguments.push("--disk".to_owned());
        arguments.push(disk.to_string());
    }
    // Hex only, so a token cannot add anything to the command line.
    for (number, token) in confirmed {
        arguments.push("--confirmed".to_owned());
        arguments.push(format!("{number}={token}"));
    }
    if allow_virtual {
        arguments.push("--allow-virtual".to_owned());
    }
    Ok(arguments)
}

/// Where the helper may be: next to this program, and for a development build also the
/// repository's build folder. That folder is a path of the machine the program was built on, so a
/// released program must never start something from it with administrator rights.
fn helper_places(here: &Path, development: bool) -> Vec<PathBuf> {
    let mut places = vec![here.with_file_name(HELPER)];
    if development {
        places.push(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../target/debug")
                .join(HELPER),
        );
    }
    places
}

/// The command line tool that does the writing, beside this program.
const HELPER: &str = if cfg!(windows) {
    "ck-forge.exe"
} else {
    "ck-forge"
};

pub(super) fn forge_exe() -> Result<PathBuf, String> {
    let here = std::env::current_exe().map_err(|e| e.to_string())?;
    helper_places(&here, cfg!(debug_assertions))
        .into_iter()
        .find(|path| path.is_file())
        .ok_or_else(|| format!("The program {HELPER} was not found next to this program."))
}

/// The team that signed a program, from the report `codesign -d --verbose=2` prints. None for a
/// program that is signed ad hoc or not at all.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn team_of(report: &str) -> Option<&str> {
    report
        .lines()
        .find_map(|line| line.strip_prefix("TeamIdentifier="))
        .map(str::trim)
        .filter(|team| !team.is_empty() && *team != "not set")
}

/// The code signing requirement of a helper made by `team`: a certificate chain that ends at Apple
/// and a leaf certificate of that team. Nothing but the letters and digits of a team id gets in.
// Used on macOS, where the helper is checked; the text is built, and tested, everywhere.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn requirement(team: &str) -> Option<String> {
    (!team.is_empty() && team.chars().all(|c| c.is_ascii_alphanumeric()))
        .then(|| format!("anchor apple generic and certificate leaf[subject.OU] = \"{team}\""))
}

/// On macOS the helper is a file inside an app that the person who installed it can write to, and
/// it runs as root after the password prompt. So before the prompt: it must carry a valid
/// signature that chains to Apple, and when this program was signed by a team (every released build),
/// the same team in the signing certificate.
/// A development build is unsigned and skips this. A program that cannot tell its own team (ad hoc
/// signature) cannot compare, and the signature check alone remains.
#[cfg(target_os = "macos")]
pub(super) fn check_helper(exe: &Path) -> Result<(), String> {
    if cfg!(debug_assertions) {
        return Ok(());
    }
    let refused = || {
        format!(
            "The program {HELPER} next to this program is not signed correctly, so it was not started with administrator rights. Please install Keeper Forge again."
        )
    };
    // `codesign` prints its report on the error output.
    let here = std::env::current_exe().map_err(|e| e.to_string())?;
    let own_team = Command::new("/usr/bin/codesign")
        .args(["-d", "--verbose=2"])
        .arg(&here)
        .output()
        .ok()
        .and_then(|report| {
            let text = String::from_utf8_lossy(&report.stderr).into_owned()
                + &String::from_utf8_lossy(&report.stdout);
            team_of(&text).map(str::to_owned)
        });
    let mut verify = Command::new("/usr/bin/codesign");
    verify.args(["--verify", "--strict"]);
    if let Some(team) = &own_team {
        // The signer must chain to Apple and carry this program's team: a string read from the
        // helper's own report would prove nothing.
        verify.arg(format!("-R={}", requirement(team).ok_or_else(refused)?));
    }
    let valid = verify
        .arg(exe)
        .output()
        .map_err(|e| format!("The signature of {HELPER} could not be checked: {e}"))?;
    if valid.status.success() {
        Ok(())
    } else {
        Err(refused())
    }
}

#[cfg(not(target_os = "macos"))]
#[allow(clippy::unnecessary_wraps)]
pub(super) fn check_helper(_exe: &Path) -> Result<(), String> {
    Ok(())
}

/// `text` as one single-quoted word of a POSIX shell: only the quote itself is special inside.
pub(super) fn quote_posix(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The paths and arguments as one line for a POSIX shell, every word quoted. It holds no password:
/// the images carry the settings.
// Used where the macOS permission prompt is started; the line is built, and tested, everywhere.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn shell_line(exe: &Path, arguments: &[String]) -> String {
    let mut words = vec![quote_posix(&exe.display().to_string())];
    words.extend(arguments.iter().map(|word| quote_posix(word)));
    words.join(" ")
}

/// Starts the helper with administrator rights, hidden, through the permission prompt of this
/// system. The program and its arguments are never part of a script text that could be changed by
/// a file name: they travel in environment variables or as separate arguments.
#[cfg(windows)]
pub(super) fn start_elevated(
    exe: &Path,
    arguments: &[String],
) -> Result<std::process::Child, String> {
    let mut powershell = ck_writer::powershell_command();
    powershell
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "Start-Process -FilePath $env:CK_EXE -ArgumentList $env:CK_ARGS -Verb RunAs \
                 -WindowStyle Hidden -Wait",
        ])
        .env("CK_EXE", exe)
        .env("CK_ARGS", arguments.join(" "));
    // The elevated helper starts hidden, but PowerShell itself would still show a console.
    ck_writer::without_console_window(&mut powershell)
        .spawn()
        .map_err(|e| format!("The writer could not be started: {e}"))
}

/// On macOS: the system's own password dialog, through `/usr/bin/osascript`. The command line is
/// the script's argument, not part of the script, and every word of it is quoted for the shell.
#[cfg(target_os = "macos")]
pub(super) fn start_elevated(
    exe: &Path,
    arguments: &[String],
) -> Result<std::process::Child, String> {
    // Full path so a trojan `osascript` earlier on PATH cannot capture the admin prompt.
    Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv",
            "-e",
            "do shell script (item 1 of argv) with administrator privileges",
            "-e",
            "end run",
        ])
        .arg(shell_line(exe, arguments))
        .spawn()
        .map_err(|e| format!("The writer could not be started: {e}"))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub(super) fn start_elevated(
    _exe: &Path,
    _arguments: &[String],
) -> Result<std::process::Child, String> {
    Err("Writing sticks directly is not supported on this system.".to_owned())
}

/// Writes `images` to the disks with `ck-forge stick write`, started through the permission prompt
/// of the system, and follows its progress file. When `cancel` is set the cancel file is
/// created, which the helper sees between blocks.
fn write_elevated(
    images: &[PathBuf],
    work: &Path,
    request: &Request,
    cancel: &AtomicBool,
    report: &dyn Fn(Progress),
) -> Result<(Option<HelperState>, bool), String> {
    let exe = forge_exe()?;
    check_helper(&exe)?;
    let progress_file = work.join("progress.json");
    let cancel_file = work.join("cancel");
    // A shell quotes every word itself, so there the paths are given as they are.
    let arguments = if cfg!(windows) {
        elevated_arguments(
            images,
            &request.disks,
            &request.confirmed,
            request.allow_virtual,
            &progress_file,
            &cancel_file,
        )?
    } else {
        write_arguments(
            |path| Ok(path.display().to_string()),
            images,
            &request.disks,
            &request.confirmed,
            request.allow_virtual,
            &progress_file,
            &cancel_file,
        )?
    };
    step(&format!(
        "helper: starting {} for {} image(s)",
        exe.display(),
        images.len()
    ));
    let mut child = start_elevated(&exe, &arguments)?;
    let mut last_state = String::new();
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            break status;
        }
        if cancel.load(Ordering::Relaxed) {
            let _ = std::fs::write(&cancel_file, b"cancel");
        }
        let state = read_state(&progress_file);
        if let Some(state) = &state
            && state.state != last_state
        {
            step(&format!("helper: state {}", state.state));
            last_state.clone_from(&state.state);
        }
        if let Some(progress) = state.as_ref().and_then(progress_of) {
            report(progress);
        }
        std::thread::sleep(Duration::from_millis(500));
    };
    let finished = read_state(&progress_file);
    step(&format!(
        "helper: exited ({status}); last state {:?}, message {:?}, failed sticks {:?}",
        finished.as_ref().map(|f| &f.state),
        finished.as_ref().and_then(|f| f.message.as_ref()),
        finished.as_ref().map(|f| &f.failed)
    ));
    Ok((finished, status.success()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn made(name: &str, registered: bool) -> MadeStick {
        MadeStick {
            id: StickId::parse(name).expect("id"),
            config_sha256: String::new(),
            disk: None,
            registered,
        }
    }

    #[test]
    fn the_work_folder_has_a_random_name_and_is_private() {
        let (a, b) = (work_folder().expect("a"), work_folder().expect("b"));
        assert_ne!(a.path(), b.path());
        let name = |folder: &tempfile::TempDir| {
            folder
                .path()
                .file_name()
                .expect("name")
                .to_string_lossy()
                .into_owned()
        };
        // Not a name that can be computed beforehand, as `ck-sticks-<pid>` was.
        assert!(name(&a).starts_with("ck-sticks-") && name(&a) != name(&b));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(a.path())
                .expect("folder")
                .permissions()
                .mode();
            assert_eq!(mode & 0o077, 0, "{mode:o}");
        }
    }

    #[test]
    fn the_helper_requirement_names_the_team_and_refuses_odd_team_text() {
        assert_eq!(
            requirement("ABCDE12345").as_deref(),
            Some("anchor apple generic and certificate leaf[subject.OU] = \"ABCDE12345\"")
        );
        assert_eq!(requirement(""), None);
        assert_eq!(requirement("A\" or anchor apple"), None);
    }

    #[test]
    fn the_team_comes_from_the_codesign_report_and_not_from_an_ad_hoc_signature() {
        let signed = "Executable=/Applications/Keeper Forge.app/Contents/MacOS/ck-forge\nIdentifier=ck-forge\nAuthority=Developer ID Application: Example (ABCDE12345)\nTeamIdentifier=ABCDE12345\n";
        assert_eq!(team_of(signed), Some("ABCDE12345"));
        assert_eq!(team_of("Signature=adhoc\nTeamIdentifier=not set\n"), None);
        assert_eq!(team_of("Identifier=ck-forge\n"), None);
        assert_eq!(team_of("TeamIdentifier=\n"), None);
    }

    #[test]
    fn a_failed_write_retires_every_stick_the_hub_knows_and_reports_the_ones_it_could_not() {
        let sticks = [
            made("stick-a", true),
            made("stick-b", true),
            // A first-boot enrolment stick: the Hub has no stick of that id to retire.
            made("stick-c", false),
            made("stick-d", true),
        ];
        let mut tried = Vec::new();
        let failed = retire_unwritten(&sticks, |id| {
            tried.push(id.to_owned());
            if id == "stick-b" {
                Err("hub down".to_owned())
            } else {
                Ok(())
            }
        });
        assert_eq!(tried, ["stick-a", "stick-b", "stick-d"]);
        assert_eq!(failed, ["stick-b"]);
    }

    #[test]
    fn every_stick_of_a_failed_write_leaves_the_registry_and_the_ones_that_stay_are_named() {
        let sticks = [
            made("stick-a", true),
            made("stick-b", false),
            made("stick-c", true),
        ];
        let mut tried = Vec::new();
        let problems = unregister(&sticks, |id| {
            tried.push(id.to_string());
            if id.as_str() == "stick-b" {
                Err("locked".to_owned())
            } else {
                Ok(())
            }
        });
        assert_eq!(tried, ["stick-a", "stick-b", "stick-c"]);
        assert_eq!(problems.len(), 1);
        assert!(problems[0].contains("stick-b") && !problems[0].contains("stick-a"));
        assert_eq!(unregister(&sticks, |_| Ok(())).len(), 0);
    }

    fn state(text: &str) -> Option<HelperState> {
        serde_json::from_str(text).ok()
    }

    /// The ids that stay to be removed and retired, and the ids recorded as written.
    fn settled(text: &str) -> (Vec<String>, Vec<String>, bool) {
        let mut sticks = vec![
            made("stick-a", true),
            made("stick-b", true),
            made("stick-c", false),
        ];
        let mut recorded = Vec::new();
        let ids = |sticks: &[MadeStick]| sticks.iter().map(|s| s.id.to_string()).collect();
        let result = settle(state(text), true, &mut sticks, |written| {
            recorded = ids(written);
        });
        (ids(&sticks), recorded, result.is_ok())
    }

    #[test]
    fn a_partly_failed_write_keeps_only_the_sticks_the_helper_confirmed() {
        let (gone, kept, ok) = settled(r#"{"state":"error","message":"x","failed":[1]}"#);
        assert_eq!(gone, ["stick-b"]);
        assert_eq!(kept, ["stick-a", "stick-c"]);
        assert!(!ok);
        let (gone, kept, ok) = settled(r#"{"state":"done","sha256":"abc"}"#);
        assert!(ok && gone.len() == 3 && kept.len() == 3);
    }

    #[test]
    fn nothing_is_confirmed_when_the_list_of_failed_sticks_is_missing_or_cannot_be_believed() {
        for text in [
            // The helper died, was cancelled as a whole, or finished without a hash.
            r#"{"state":"writing","done":1,"total":9}"#,
            r#"{"state":"cancelled","message":"x","failed":[]}"#,
            r#"{"state":"error","message":"x"}"#,
            r#"{"state":"done","failed":[]}"#,
            // No file, or one that cannot be read.
            "",
            r#"{"state":"error","failed":[1"#,
            r#"{"state":"error","failed":[-1]}"#,
            r#"{"state":"error","failed":["1"]}"#,
            r#"{"state":"error","failed":null}"#,
            r#"{"state":"error","failed":[3]}"#,
            r#"{"state":"error","failed":[0,18446744073709551615]}"#,
        ] {
            let (gone, kept, ok) = settled(text);
            assert_eq!(gone, ["stick-a", "stick-b", "stick-c"], "{text}");
            assert!(kept.is_empty() && !ok, "{text}");
        }
    }

    #[test]
    fn a_path_cannot_add_arguments_to_the_elevated_helper() {
        assert_eq!(
            quote(Path::new(r"C:\My Images\stick.img")).as_deref(),
            Ok(r#""C:\My Images\stick.img""#)
        );
        // A quote would end the argument early and start new ones, such as `--to <any file>`.
        assert!(quote(Path::new(r#"x.img" --to "C:\Windows\win.ini"#)).is_err());
        // A backslash before the closing quote would make the quote part of the argument.
        assert!(quote(Path::new(r"C:\folder\")).is_err());
    }

    #[test]
    fn a_quote_in_a_name_cannot_end_a_shell_word() {
        assert_eq!(quote_posix("a'b"), r"'a'\''b'");
    }

    #[test]
    fn the_macos_command_line_quotes_every_word_and_holds_no_password() {
        let arguments = write_arguments(
            |path| Ok(path.display().to_string()),
            &[PathBuf::from("/tmp/it's a.img")],
            &[3],
            &[(3, "ab12".to_owned())],
            false,
            Path::new("/tmp/p.json"),
            Path::new("/tmp/stop"),
        )
        .expect("arguments");
        let line = shell_line(
            Path::new("/Applications/Keeper Forge.app/ck-forge"),
            &arguments,
        );
        assert!(line.starts_with("'/Applications/Keeper Forge.app/ck-forge' 'stick' 'write' "));
        // The quote inside the name cannot end the word and start another command.
        assert!(line.contains(r"'/tmp/it'\''s a.img'"));
        assert!(line.ends_with("'--confirmed' '3=ab12'"));
    }

    #[test]
    fn the_elevated_command_line_holds_paths_and_disk_numbers_and_never_the_wifi_password() {
        let request = Request {
            base: PathBuf::from("base.img"),
            profile: PathBuf::from("p.json"),
            disks: vec![3, 4],
            confirmed: vec![(3, "ab12".to_owned()), (4, "cd34".to_owned())],
            to_file: None,
            allow_virtual: true,
            allow_no_docs: false,
            pick: crate::state::WritePick::default(),
        };
        let arguments = elevated_arguments(
            &[PathBuf::from("a.img"), PathBuf::from("b.img")],
            &request.disks,
            &request.confirmed,
            request.allow_virtual,
            Path::new("progress.json"),
            Path::new("stop"),
        )
        .expect("arguments");
        let line = arguments.join(" ");
        assert_eq!(
            line,
            r#"stick write "a.img" "b.img" --yes --progress-file "progress.json" --cancel-file "stop" --disk 3 --disk 4 --confirmed 3=ab12 --confirmed 4=cd34 --allow-virtual"#
        );
    }

    #[test]
    fn the_stick_gets_the_wifi_password_the_network_tab_saved_in_the_hub() {
        let mut profile = Profile::template();
        profile.settings.wifi = Some(ck_protocol::Wifi {
            ssid: "venue".to_owned(),
            password: None,
            security: None,
            hidden: false,
        });
        // Built at runtime so secret scanners do not flag a fixture as a hard-coded credential.
        let saved = ["from", "the", "network", "tab"].join(" ");
        take_hub_password(
            &mut profile,
            Ok::<_, String>(Some(WifiPassword::new(&saved))),
        )
        .expect("taken");
        let wifi = profile.settings.wifi.as_ref().expect("wifi");
        assert_eq!(
            wifi.password.as_ref().map(WifiPassword::expose),
            Some(saved.as_str())
        );
        // The Hub not answering stops the write instead of making sticks for an open network.
        assert!(
            take_hub_password(&mut profile, Err("down"))
                .unwrap_err()
                .contains("down")
        );
    }

    #[test]
    fn a_secured_wifi_network_without_a_password_stops_the_write() {
        let mut profile = Profile::template();
        let mut wifi = ck_protocol::Wifi {
            ssid: "venue".to_owned(),
            password: None,
            security: None,
            hidden: false,
        };
        profile.settings.wifi = Some(wifi.clone());
        assert!(check_wifi_password(&profile).unwrap_err().contains("venue"));
        wifi.security = Some(ck_protocol::WifiSecurity::Open);
        profile.settings.wifi = Some(wifi);
        assert!(check_wifi_password(&profile).is_ok());
    }

    #[test]
    fn a_refusal_by_macos_says_where_to_allow_the_write() {
        let refused = "Operation not permitted (os error 1)".to_owned();
        let told = explain(refused.clone(), true);
        assert!(told.starts_with(&refused) && told.contains("Full Disk Access"));
        // Other errors, and other systems, are told as they are.
        assert_eq!(explain(refused.clone(), false), refused);
        assert_eq!(
            explain("disk 3 is too small".to_owned(), true),
            "disk 3 is too small"
        );
    }

    #[test]
    fn only_a_finished_and_checked_write_is_a_success() {
        let done = state(r#"{"state":"done","sha256":"abc"}"#);
        assert_eq!(outcome(done, true), Ok("abc".to_owned()));
        // Even a zero exit is no success without the helper saying it finished.
        assert!(outcome(state(r#"{"state":"writing","done":1,"total":9}"#), true).is_err());
        assert!(outcome(None, true).is_err());
    }

    #[test]
    fn a_refused_permission_a_cancel_and_an_error_each_say_what_happened() {
        let refused = outcome(None, false).unwrap_err();
        assert!(refused.contains("permission was refused"), "{refused}");
        let cancelled = outcome(state(r#"{"state":"cancelled","message":"x"}"#), false);
        assert!(cancelled.unwrap_err().contains("must be written again"));
        let failed = outcome(
            state(r#"{"state":"error","message":"disk 3 is gone"}"#),
            false,
        );
        assert_eq!(failed, Err("disk 3 is gone".to_owned()));
    }

    #[test]
    fn progress_shows_writing_then_checking_and_nothing_before_a_total_is_known() {
        assert_eq!(progress_of(&state(r#"{"state":"writing"}"#).unwrap()), None);
        let writing = state(r#"{"state":"writing","done":5,"checked":2,"total":10}"#).unwrap();
        let progress = progress_of(&writing).expect("progress");
        assert_eq!(
            (progress.phase, progress.done, progress.checked),
            ("writing", 5, 2)
        );
        let checking = state(r#"{"state":"checking","done":10,"checked":4,"total":10}"#).unwrap();
        assert_eq!(progress_of(&checking).expect("progress").phase, "checking");
    }

    #[test]
    fn only_a_development_build_looks_for_the_helper_in_the_build_folder() {
        let here = Path::new(r"C:\Program Files\Keeper Forge\keeper-forge.exe");
        let beside = here.with_file_name(HELPER);
        assert_eq!(helper_places(here, false), std::slice::from_ref(&beside));
        let development = helper_places(here, true);
        assert_eq!(development.len(), 2);
        assert_eq!(development[0], beside);
    }

    #[test]
    fn a_stick_written_while_signed_out_still_knows_the_hub() {
        let mut profile = Profile::template();
        profile.settings.api.url.clear();
        assert_eq!(stick_profile(&profile).settings.api.url, HUB_URL);
    }

    #[test]
    fn every_stick_of_a_write_gets_the_profile_as_it_was_when_the_write_began() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("profile.json");
        let mut profile = Profile::template();
        "before".clone_into(&mut profile.name);
        profile.save(&path).expect("saved");
        let request = Request {
            base: PathBuf::from("no-such-base.img"),
            profile: path.clone(),
            // Numbers only: nothing here lists or opens a disk.
            disks: vec![98, 99],
            confirmed: Vec::new(),
            to_file: None,
            allow_virtual: false,
            allow_no_docs: false,
            pick: crate::state::WritePick::default(),
        };
        let mut seen = Vec::new();
        let images = each_image(
            &request,
            None,
            &AtomicBool::new(false),
            folder.path(),
            &|_| {},
            |_, snapshot, _| {
                seen.push(snapshot.profile.name.clone());
                "after".clone_into(&mut profile.name);
                profile.save(&path).map_err(|e| e.to_string())
            },
        )
        .expect("images");
        assert_eq!(seen, ["before", "before"]);
        assert_eq!(images.len(), 2);
    }

    #[test]
    fn without_a_hub_session_the_profiles_data_recipient_is_not_written() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("profile.json");
        let mut profile = Profile::template();
        profile.settings.data_recipient =
            Some("age15feryxhrdz9m6y09mr8wrerwzgj6f8ntxvhxyrdlm5aahn0t09nl4ujy86".to_owned());
        profile.save(&path).expect("saved");
        let request = Request {
            base: PathBuf::from("no-such-base.img"),
            profile: path,
            disks: vec![98],
            confirmed: Vec::new(),
            to_file: None,
            allow_virtual: false,
            allow_no_docs: false,
            pick: crate::state::WritePick::default(),
        };
        let mut recipients = Vec::new();
        each_image(
            &request,
            None,
            &AtomicBool::new(false),
            folder.path(),
            &|_| {},
            |_, snapshot, _| {
                recipients.push(snapshot.profile.settings.data_recipient.clone());
                Ok(())
            },
        )
        .expect("images");
        assert_eq!(recipients, [None]);
    }

    #[test]
    fn a_cancel_before_the_first_image_stops_everything_and_writes_nothing() {
        let request = Request {
            base: PathBuf::from("no-such-base.img"),
            profile: PathBuf::from("no-such-profile.json"),
            // A disk number that is only read about, never opened: the job stops first.
            disks: vec![99],
            confirmed: Vec::new(),
            to_file: None,
            allow_virtual: false,
            allow_no_docs: false,
            pick: crate::state::WritePick::default(),
        };
        let cancel = AtomicBool::new(true);
        let work = tempfile::tempdir().expect("folder");
        let result = make_and_write(
            &request,
            None,
            &cancel,
            work.path(),
            &|_| {},
            &mut Vec::new(),
        );
        assert_eq!(result, Err(CANCELLED_BEFORE_WRITING.to_owned()));
    }

    #[test]
    fn a_write_without_a_hub_session_is_refused_before_anything_is_built() {
        let request = Request {
            base: PathBuf::from("no-such-base.img"),
            profile: PathBuf::from("no-such-profile.json"),
            disks: vec![99],
            confirmed: Vec::new(),
            to_file: None,
            allow_virtual: false,
            allow_no_docs: false,
            pick: crate::state::WritePick::default(),
        };
        let work = tempfile::tempdir().expect("folder");
        let result = make_and_write(
            &request,
            None,
            &AtomicBool::new(false),
            work.path(),
            &|_| {},
            &mut Vec::new(),
        );
        assert_eq!(result, Err(NOT_SIGNED_IN.to_owned()));
    }

    #[test]
    fn failed_enrolment_build_retires_minted_stick_when_minting_succeeded() {
        let id = StickId::parse("12345678-1234-1234-1234-1234567890ab").expect("id");

        let mut called = false;
        let msg = retire_minted_stick(None, &AdminError::Hub("bad base".into()), |_| {
            called = true;
            Ok(())
        });
        assert!(!called);
        assert_eq!(msg, "bad base");

        let mut retired = Vec::new();
        let msg = retire_minted_stick(Some(&id), &AdminError::Hub("signing failed".into()), |s| {
            retired.push(s.to_owned());
            Ok(())
        });
        assert_eq!(retired, [id.as_str()]);
        assert_eq!(msg, "signing failed");

        let msg = retire_minted_stick(Some(&id), &AdminError::Hub("write failed".into()), |_| {
            Err(AdminError::NoSuchStick)
        });
        assert_eq!(msg, "write failed");

        let msg = retire_minted_stick(Some(&id), &AdminError::Hub("write failed".into()), |_| {
            Err(AdminError::Hub("hub unreachable".into()))
        });
        assert!(msg.contains("write failed"));
        assert!(msg.contains(id.as_str()));
        assert!(msg.contains("hub unreachable"));
    }
}
