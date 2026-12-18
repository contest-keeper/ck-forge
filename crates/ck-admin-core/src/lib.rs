//! What the admin does: contest profiles, the stick registry and new stick identities.
//!
//! The command line and the admin window both use this crate, so they behave the same.

mod admin_password;
mod error;
mod file;
mod hardware;
mod host_wifi;
mod host_wifi_macos;
mod hub;
mod hub_docs;
mod hub_images;
mod hub_profile;
mod image;
mod language;
mod profile;
mod registry;
mod stick;
mod stick_check;
mod stick_evidence;
mod stick_files;
pub mod vault;
mod wallpaper;

pub use admin_password::HubSecret;
pub use ck_base_image::{
    CatalogApp, Entry as CatalogEntry, Options as CreateOptions, Record as BaseRecord,
    Step as CreateStep, apps, catalog, create_base_image, detect_image, find as find_catalog_entry,
    icons_dir, import_image, import_image_cancellable, load_app_catalog, valid_package,
};
pub use error::Error;
pub use file::{default_cache, folder_of};
pub use hardware::HardwareId;
pub use host_wifi::{
    HostWifi, cancel_location_wait, host_wifi, host_wifi_name, host_wifi_password_of,
    is_location_problem, list_host_wifi, open_location_settings, request_location_access,
};
pub use hub::{
    HubContest, HubNotice, HubProfile, HubRound, HubSession, HubStick, HubStickDisk,
    MintedEnrolmentCode, Organization, Pairing, PairingEnd, ProfileSummary, Pushed,
    choose_organization, delete_profile, fetch_data_recipient, fetch_privacy_notice, fetch_profile,
    list_contests, list_organizations, list_profiles, list_sticks, mint_enrolment_code,
    new_profile_id, pick_organization, push_registry, push_registry_signed_in, record_config_hash,
    record_stick_write, retire_stick_credential, sign_out, sign_settings, start_pairing,
    upload_profile, wait_for_pairing, watch_pairing,
};
pub use hub_docs::{
    LibraryDoc, MAX_UPLOAD_BYTES, StickDocs, contest_doc_url, contest_picks, download_library_doc,
    list_library, save_contest_picks, upload_library_doc,
};
pub use hub_images::{
    HubImage, HubImageDownload, HubImageStep, download_hub_image, list_hub_images,
    prepare_hub_image_download,
};
pub use hub_profile::{
    HUB_URL, LoadedProfile, load_hub_profile, peek_hub_profile, save_hub_profile,
    sync_wifi_password,
};
#[cfg(feature = "legacy-token-builders")]
pub use image::{Built, build_image, build_thin_image};
pub use image::{
    EnrolmentBuild, ImageConfiguration, SignSettings, build_enrolment_image, check_one_stick,
    configure_image, enrolment_config_sha256, image_configuration, image_refuses,
    image_too_old_for, requires_signed_settings, show_image, stick_config_sha256,
    supports_enrolment,
};
pub use language::{LANGUAGES, Language, bookmark_tag, language_name, set_language};
pub use profile::{
    ALWAYS_ALLOWED_DOMAINS, ContestBookmark, ContestChoice, Profile, StickKeyWindow, added_sites,
    contest_url, follow_contest, site_of,
};
pub use registry::{CredentialScope, Registry, RegistryEntry};
pub use stick::local_now;
#[cfg(feature = "legacy-token-builders")]
pub use stick::make_stick_config;
pub use stick_check::{
    CheckProgress, CheckStage, EfiCheck, PartitionCheck, StickCheck, check_stick,
    check_stick_readers, check_stick_verified,
};
pub use stick_evidence::{
    AlignedDisk, EvidenceFile, Recovery, StickEvidence, read_stick_evidence, read_stick_id,
    recover_stick_evidence, send_stick_evidence,
};
pub use stick_files::{
    FILES_FOLDER, ProfileFile, StickFiles, add_file, capacity as files_capacity, copy_files,
    remove_file, sanitise_name,
};
pub use wallpaper::{MAX_WALLPAPER_BYTES, Wallpaper, add_wallpaper, wallpaper_data_url};
