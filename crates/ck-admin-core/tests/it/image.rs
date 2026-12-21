use std::path::PathBuf;

use ck_admin_core::{
    Built, Error, Profile, Registry, build_image, build_thin_image, configure_image, show_image,
};
use ck_protocol::LocalDateTime;
use tempfile::TempDir;

fn time() -> LocalDateTime {
    "2026-11-10T15:22".parse().expect("valid time")
}

fn profile(team: &str) -> Profile {
    let mut profile = Profile::template();
    team.clone_into(&mut profile.settings.team);
    profile
}

/// A folder with a base image, and where the registry of the test goes.
struct Fixture {
    dir: TempDir,
    base: PathBuf,
    registry: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        let dir = TempDir::new().expect("temp dir");
        let base = crate::support::make_image(&dir, "base.img");
        let registry = dir.path().join("registry.json");
        Self {
            dir,
            base,
            registry,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn build_thin(&self, out: &str, profile: &Profile) -> Result<Built, Error> {
        build_thin_image(
            &self.base,
            &self.path(out),
            profile,
            None,
            &self.registry,
            time(),
            None,
            |_, _| {},
        )
    }

    fn build(&self, out: &str, profile: &Profile) -> Result<Built, Error> {
        build_image(
            &self.base,
            &self.path(out),
            profile,
            None,
            &self.registry,
            time(),
            |_, _| {},
        )
    }
}

#[test]
fn builds_a_stick_image_and_registers_it() {
    let fixture = Fixture::new();
    let before = std::fs::read(&fixture.base).expect("read base");

    let built = fixture
        .build("stick-1.img", &profile("Team A"))
        .expect("build");

    assert_eq!(
        std::fs::read(&fixture.base).expect("read base"),
        before,
        "base untouched"
    );
    assert_eq!(
        show_image(&fixture.path("stick-1.img")).expect("show"),
        built.config
    );
    let registry = Registry::load(&fixture.registry).expect("registry");
    let entry = &registry.list()[0];
    assert_eq!(entry.stick_id, built.config.stick_id);
    assert_eq!(entry.token, built.config.token);
    assert_eq!(entry.image, "stick-1.img");
}

#[test]
fn a_bad_profile_stops_before_any_copy() {
    let fixture = Fixture::new();
    let mut bad = Profile::template();
    bad.settings.api.heartbeat_s = 0;
    let error = fixture.build("out.img", &bad).expect_err("invalid");
    assert!(matches!(error, Error::InvalidProfile(_)));
    assert!(!fixture.path("out.img").exists());
}

#[test]
fn a_failed_build_leaves_no_image_behind() {
    let mut fixture = Fixture::new();
    // The registry path is a folder, so registering fails after the copy and the settings write.
    fixture.registry = fixture.path("registry-folder");
    std::fs::create_dir(&fixture.registry).expect("folder");
    fixture.build("out.img", &profile("A")).expect_err("fails");
    assert!(
        !fixture.path("out.img").exists(),
        "the half-made image is removed"
    );
}

#[test]
fn never_overwrites_an_existing_image() {
    let fixture = Fixture::new();
    let taken = crate::support::make_image(&fixture.dir, "taken.img");
    let before = std::fs::read(&taken).expect("read");
    fixture
        .build("taken.img", &profile("A"))
        .expect_err("exists");
    assert_eq!(std::fs::read(&taken).expect("read"), before);
}

#[test]
fn configure_changes_the_settings_and_the_registry_labels_but_keeps_the_identity() {
    let fixture = Fixture::new();
    let out = fixture.path("stick.img");
    let built = fixture.build("stick.img", &profile("Old")).expect("build");

    let mut new = profile("New");
    new.settings.site = "Lab 2".to_owned();
    "Autumn Contest".clone_into(&mut new.name);
    let changed = configure_image(&out, &new, None, &fixture.registry, None).expect("configure");

    assert_eq!(changed.settings.team, "New");
    assert_eq!(changed.stick_id, built.config.stick_id);
    assert_eq!(changed.token, built.config.token);
    assert_eq!(changed.created_at, built.config.created_at);
    assert_eq!(show_image(&out).expect("show"), changed);

    let registry = Registry::load(&fixture.registry).expect("registry");
    let entry = registry.find(&built.config.stick_id).expect("entry");
    assert_eq!(
        (
            entry.team.as_str(),
            entry.site.as_str(),
            entry.contest.as_str()
        ),
        ("New", "Lab 2", "Autumn Contest")
    );
    assert_eq!(
        entry.token, built.config.token,
        "the secret is never changed"
    );
}

#[test]
fn configure_refuses_settings_the_agent_would_refuse_on_this_stick() {
    let fixture = Fixture::new();
    let out = fixture.path("stick.img");
    let built = fixture.build("stick.img", &profile("Old")).expect("build");

    // Fine as settings, but the computer name of this stick would be empty.
    let mut unusable = profile("!!!");
    "{team}".clone_into(&mut unusable.settings.branding.computer_name_pattern);
    let error =
        configure_image(&out, &unusable, None, &fixture.registry, None).expect_err("refused");
    assert!(matches!(error, Error::InvalidProfile(_)), "{error}");
    assert_eq!(
        show_image(&out).expect("show"),
        built.config,
        "the stick is unchanged"
    );
}

#[test]
fn a_plain_image_has_no_settings_to_show_or_change() {
    let fixture = Fixture::new();
    assert!(matches!(
        show_image(&fixture.base),
        Err(Error::ImageNotConfigured)
    ));
    assert!(matches!(
        configure_image(
            &fixture.base,
            &Profile::template(),
            None,
            &fixture.registry,
            None
        ),
        Err(Error::ImageNotConfigured)
    ));
}

#[test]
fn the_profile_name_becomes_the_contest_name_on_the_stick() {
    let fixture = Fixture::new();
    let mut named = profile("A");
    "Spring Contest".clone_into(&mut named.name);
    let built = fixture.build("stick.img", &named).expect("build");
    assert_eq!(built.config.settings.contest.name, "Spring Contest");
    assert_eq!(
        show_image(&fixture.path("stick.img"))
            .expect("show")
            .settings
            .contest
            .name,
        "Spring Contest"
    );

    // A name set in the settings wins over the profile's name.
    let mut explicit = profile("B");
    "Profile name".clone_into(&mut explicit.name);
    "Settings name".clone_into(&mut explicit.settings.contest.name);
    assert_eq!(explicit.stick_settings().contest.name, "Settings name");
}

#[test]
fn configure_works_without_a_registry_file_and_does_not_create_one() {
    let fixture = Fixture::new();
    fixture.build("stick.img", &profile("Old")).expect("build");
    let elsewhere = fixture.path("other-registry.json");
    configure_image(
        &fixture.path("stick.img"),
        &profile("New"),
        None,
        &elsewhere,
        None,
    )
    .expect("configure");
    assert!(!elsewhere.exists());
}

#[test]
fn sticks_of_one_contest_get_machine_numbers_one_after_another() {
    let fixture = Fixture::new();
    let mut numbers = Vec::new();
    for name in ["1.img", "2.img", "3.img"] {
        let built = fixture.build(name, &profile("A")).expect("build");
        numbers.push(built.config.machine_number);
    }
    assert_eq!(numbers, [Some(1), Some(2), Some(3)]);
    assert_eq!(
        show_image(&fixture.path("3.img"))
            .expect("show")
            .machine_number,
        Some(3)
    );

    // Changing the settings of a stick never changes its number.
    let changed = configure_image(
        &fixture.path("2.img"),
        &profile("B"),
        None,
        &fixture.registry,
        None,
    )
    .expect("configure");
    assert_eq!(changed.machine_number, Some(2));
}

#[test]
fn a_thin_image_holds_only_the_start_of_the_base_and_writes_as_the_whole_stick() {
    let fixture = Fixture::new();
    let base_bytes = std::fs::read(&fixture.base).expect("read base");
    let built = fixture
        .build_thin("thin.img", &profile("Team A"))
        .expect("build");
    let thin = fixture.path("thin.img");

    // Only the start is copied, and the settings can be read from it.
    let head = usize::try_from(std::fs::metadata(&thin).expect("thin").len()).expect("fits");
    assert!(head < base_bytes.len(), "{head}");
    assert_eq!(show_image(&thin).expect("show"), built.config);
    assert!(built.base_sha256.is_none());
    assert_eq!(std::fs::read(&fixture.base).expect("read base"), base_bytes);

    // Written, it is the base with the settings of the stick in its start.
    assert_eq!(
        ck_writer::thin::image_len(&thin).expect("length"),
        u64::try_from(base_bytes.len()).expect("fits")
    );
    let target = fixture.path("written.img");
    ck_writer::write_image(&thin, &target, |_, _, _| {}).expect("write");
    let written = std::fs::read(&target).expect("read written");
    assert_eq!(written.len(), base_bytes.len());
    assert_eq!(written[head..], base_bytes[head..], "the rest is the base");
    assert_eq!(show_image(&target).expect("show written"), built.config);

    // Nothing outside the start differs from a full copy built the same way.
    let full = fixture.build("full.img", &profile("Team A")).expect("full");
    let full_bytes = std::fs::read(fixture.path("full.img")).expect("read full");
    assert_eq!(full_bytes.len(), written.len());
    assert_eq!(full_bytes[head..], written[head..]);
    assert!(full.base_sha256.is_some());
}

#[test]
fn a_thin_image_is_registered_and_never_replaces_an_existing_file() {
    let fixture = Fixture::new();
    let built = fixture
        .build_thin("thin.img", &profile("Team A"))
        .expect("build");
    let registry = Registry::load(&fixture.registry).expect("registry");
    assert_eq!(registry.list()[0].stick_id, built.config.stick_id);
    assert_eq!(registry.list()[0].image, "thin.img");

    let again = fixture.build_thin("thin.img", &profile("Team B"));
    assert!(again.is_err());
    assert_eq!(
        show_image(&fixture.path("thin.img"))
            .expect("still the first")
            .stick_id,
        built.config.stick_id
    );
}

#[test]
fn a_thin_image_is_refused_when_its_base_changed() {
    let fixture = Fixture::new();
    fixture
        .build_thin("thin.img", &profile("Team A"))
        .expect("build");
    let thin = fixture.path("thin.img");

    let mut bytes = std::fs::read(&fixture.base).expect("read base");
    bytes[600] ^= 0xFF;
    std::fs::write(&fixture.base, bytes).expect("change base");
    let target = fixture.path("written.img");
    let error = ck_writer::write_image(&thin, &target, |_, _, _| {}).unwrap_err();
    assert!(matches!(error, ck_writer::Error::Thin(_)), "{error}");
    assert!(!target.exists(), "nothing is written for a refused image");
}

#[test]
fn a_failed_thin_build_leaves_no_image_or_manifest_behind() {
    let fixture = Fixture::new();
    let mut bad = profile("Team A");
    // An underscore cannot be in a host name, so the settings are refused.
    bad.settings.branding.computer_name_pattern = "pc_{n}".to_owned();
    assert!(fixture.build_thin("thin.img", &bad).is_err());
    assert!(!fixture.path("thin.img").exists());
    assert!(!ck_writer::thin::manifest_path(&fixture.path("thin.img")).exists());
}

#[test]
fn reads_the_stick_id_through_a_raw_device_that_takes_only_aligned_reads() {
    let mut fixture = Fixture::new();
    fixture.base = crate::support::make_image_with_config(&fixture.dir, "config-base.img");
    let built = fixture
        .build("stick-raw.img", &profile("Team A"))
        .expect("build");
    let file = std::fs::File::open(fixture.path("stick-raw.img")).expect("open");
    let mut disk = ck_admin_core::AlignedDisk::new(crate::support::StrictDevice(file));
    assert_eq!(
        ck_admin_core::read_stick_id(&mut disk).expect("stick id"),
        built.config.stick_id.to_string()
    );
}
