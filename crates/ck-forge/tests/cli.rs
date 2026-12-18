#[path = "../../ck-admin-core/tests/it/support/mod.rs"]
mod support;

use std::path::Path;
use std::process::{Command, Output};

use ck_admin_core::{
    Profile, Registry, StickFiles, Wallpaper, add_file, build_image, build_thin_image, folder_of,
    local_now, show_image,
};
use tempfile::TempDir;

/// Forge no longer has a command that writes a stick with its secret in `config.json`. A few of
/// these tests still need such a stick (the older kind that `image configure` and `stick write`
/// must keep handling), so `forge` answers the old `image build` words by calling the library.
fn legacy_build(args: &[&str], dir: &Path) -> Output {
    #[cfg(unix)]
    use std::os::unix::process::ExitStatusExt;
    #[cfg(windows)]
    use std::os::windows::process::ExitStatusExt;

    let value = |name: &str| {
        let at = args.iter().position(|a| *a == name).expect(name);
        dir.join(args[at + 1])
    };
    let run = || -> Result<(), String> {
        let profile_file = value("--profile");
        let mut profile = Profile::load(&profile_file).map_err(|e| e.to_string())?;
        if args.contains(&"--block-usb-storage") {
            profile.settings.block_usb_storage = true;
        }
        let base = value("--base");
        let wallpaper = Wallpaper::read(&profile.stick_settings(), folder_of(&profile_file))
            .map_err(|e| e.to_string())?;
        let size = wallpaper.as_ref().map_or(0, |w| w.bytes.len() as u64);
        let files = StickFiles::prepare(&profile_file, &mut profile, &base, size)
            .map_err(|e| e.to_string())?;
        let out = value("--out");
        let registry = dir.join("ck-registry.json");
        let built = if args.contains(&"--full-copy") {
            build_image(
                &base,
                &out,
                &profile,
                wallpaper.as_ref(),
                &registry,
                local_now(),
                |_, _| {},
            )
        } else {
            build_thin_image(
                &base,
                &out,
                &profile,
                wallpaper.as_ref(),
                &registry,
                local_now(),
                None,
                |_, _| {},
            )
        }
        .map_err(|e| e.to_string())?;
        if let Err(error) = files.write_to(&out) {
            ck_writer::thin::remove(&out);
            Registry::remove(&registry, &built.config.stick_id).map_err(|e| e.to_string())?;
            return Err(error.to_string());
        }
        Ok(())
    };
    let (code, stderr) = match run() {
        Ok(()) => (0_i32, String::new()),
        Err(error) => (1, error),
    };
    #[cfg(unix)]
    let status = ExitStatusExt::from_raw(code << 8);
    #[cfg(windows)]
    let status = ExitStatusExt::from_raw(code.unsigned_abs());
    Output {
        status,
        stdout: Vec::new(),
        stderr: stderr.into_bytes(),
    }
}

fn forge(args: &[&str], dir: &Path) -> Output {
    if args.starts_with(&["image", "build"]) {
        return legacy_build(args, dir);
    }
    Command::new(env!("CARGO_BIN_EXE_ck-forge"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("run ck-forge")
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

#[test]
fn image_detection_reads_os_release_instead_of_using_the_filename() {
    use std::io::{Seek, SeekFrom, Write};

    let dir = TempDir::new().expect("temp dir");
    let path = support::make_image(&dir, "fedora.img");
    let mut disk = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(&path)
        .expect("open fixture");
    let partitions = ck_image::read_partitions(&mut disk).expect("partition table");
    let root = ck_image::find_linux_root(&partitions).expect("Linux partition");
    disk.seek(SeekFrom::Start(root.start_byte()))
        .expect("seek root");
    // The small ext2 fixture contains only /usr/lib/os-release, forcing the standard fallback.
    disk.write_all(include_bytes!("fixtures/os-release.ext2"))
        .expect("write ext filesystem fixture");
    drop(disk);

    let result = forge(&["image", "detect", "fedora.img"], dir.path());

    assert!(result.status.success(), "{}", text(&result.stderr));
    let answer = text(&result.stdout);
    assert!(answer.contains("SHA-256:"), "{answer}");
    assert!(answer.contains("Ubuntu 24.04"), "{answer}");
    assert!(answer.contains("ID: ubuntu"), "{answer}");
    assert!(answer.contains("/usr/lib/os-release"), "{answer}");
}

#[test]
fn image_detection_reports_unsupported_root_filesystems() {
    let dir = TempDir::new().expect("temp dir");
    support::make_image(&dir, "ubuntu.img");

    let result = forge(&["image", "detect", "ubuntu.img"], dir.path());

    assert!(!result.status.success());
    assert!(text(&result.stderr).contains("supported Linux file system"));
}

#[test]
fn a_new_profile_passes_its_own_check_and_is_never_replaced() {
    let dir = TempDir::new().expect("temp dir");
    assert!(
        forge(&["profile", "new", "p.json"], dir.path())
            .status
            .success()
    );
    assert!(
        forge(&["profile", "check", "p.json"], dir.path())
            .status
            .success()
    );

    let again = forge(&["profile", "new", "p.json"], dir.path());
    assert_eq!(again.status.code(), Some(1));
    assert!(text(&again.stderr).contains("already exists"));
}

#[test]
fn a_picture_becomes_the_wallpaper_of_a_profile() {
    let dir = TempDir::new().expect("temp dir");
    assert!(
        forge(&["profile", "new", "p.json"], dir.path())
            .status
            .success()
    );
    std::fs::write(dir.path().join("pic.png"), b"\x89PNG").expect("picture");
    let done = forge(&["profile", "wallpaper", "p.json", "pic.png"], dir.path());
    assert!(done.status.success(), "{}", text(&done.stderr));
    assert!(text(&done.stdout).contains("wallpaper.png"));
    assert!(dir.path().join("wallpaper.png").exists());
    assert!(
        forge(&["profile", "check", "p.json"], dir.path())
            .status
            .success()
    );
}

#[test]
fn a_base_image_says_what_it_supports() {
    let dir = TempDir::new().expect("temp dir");
    let base = support::make_image(&dir, "base.img");
    let shown = forge(&["image", "support", base.to_str().unwrap()], dir.path());
    assert!(shown.status.success(), "{}", text(&shown.stderr));
    let out = text(&shown.stdout);
    assert!(out.contains("signed by the Hub: no"), "{out}");
    assert!(out.contains("First-boot enrolment: "), "{out}");
}

#[test]
fn check_lists_every_problem_and_fails() {
    let dir = TempDir::new().expect("temp dir");
    std::fs::write(
        dir.path().join("p.json"),
        r#"{"name":"x","settings":{"api":{"heartbeat_s":0},"team":"x\u0007"}}"#,
    )
    .expect("write");
    let result = forge(&["profile", "check", "p.json"], dir.path());
    assert_eq!(result.status.code(), Some(1));
    let stderr = text(&result.stderr);
    assert!(stderr.contains("heartbeat"), "{stderr}");
    assert!(stderr.contains("team"), "{stderr}");
}

#[test]
fn a_stick_built_with_the_flag_blocks_other_usb_storage() {
    let dir = TempDir::new().expect("temp dir");
    let base = support::make_image(&dir, "base.img");
    let base = base.to_str().expect("utf-8 path");
    assert!(
        forge(&["profile", "new", "p.json"], dir.path())
            .status
            .success()
    );
    for (out, extra, words) in [
        ("a.img", None, "USB storage: not blocked"),
        ("b.img", Some("--block-usb-storage"), "USB storage: blocked"),
    ] {
        let mut args = vec![
            "image",
            "build",
            "--base",
            base,
            "--out",
            out,
            "--profile",
            "p.json",
        ];
        args.extend(extra);
        let build = forge(&args, dir.path());
        assert!(build.status.success(), "{}", text(&build.stderr));
        let shown = text(&forge(&["image", "show", out], dir.path()).stdout);
        assert!(shown.contains(words), "{shown}");
    }
}

#[test]
fn builds_shows_configures_and_lists_a_stick() {
    let dir = TempDir::new().expect("temp dir");
    let base = support::make_image(&dir, "base.img");
    let base = base.to_str().expect("utf-8 path");
    assert!(
        forge(&["profile", "new", "p.json"], dir.path())
            .status
            .success()
    );

    let build = forge(
        &[
            "image",
            "build",
            "--base",
            base,
            "--out",
            "stick.img",
            "--profile",
            "p.json",
        ],
        dir.path(),
    );
    assert!(build.status.success(), "{}", text(&build.stderr));

    let shown = text(&forge(&["image", "show", "stick.img"], dir.path()).stdout);
    assert!(shown.contains("Stick:"), "{shown}");
    let registry = std::fs::read_to_string(dir.path().join("ck-registry.json")).expect("registry");
    let token = registry
        .split("\"token\": \"")
        .nth(1)
        .and_then(|rest| rest.split('"').next())
        .expect("a token in the registry");
    assert!(!shown.contains(token), "show must never print the secret");

    let configure = forge(
        &["image", "configure", "stick.img", "--profile", "p.json"],
        dir.path(),
    );
    assert!(configure.status.success(), "{}", text(&configure.stderr));

    let list = text(&forge(&["registry", "list"], dir.path()).stdout);
    assert!(list.contains("stick.img"), "{list}");
}

#[test]
fn an_unconfigured_image_is_explained() {
    let dir = TempDir::new().expect("temp dir");
    let base = support::make_image(&dir, "base.img");
    let result = forge(
        &["image", "show", base.to_str().expect("utf-8 path")],
        dir.path(),
    );
    assert_eq!(result.status.code(), Some(1));
    assert!(text(&result.stderr).contains("no settings"));
}

#[test]
fn an_enrolment_image_shows_no_code_and_cannot_be_written_to_several_targets() {
    let dir = TempDir::new().expect("temp dir");
    let image = support::make_image_with_config(&dir, "enrolling.img");
    let code = "ABCD-EFGH-JKLM-NPQR-STUV";
    let config = serde_json::json!({
        "schema": ck_protocol::ENROLMENT_SCHEMA,
        "stick_id": "enrolling-stick",
        "created_at": "2026-11-19T11:08:13",
        "enrolment_code": code,
    });
    ck_image::write_config_file(&image, "config.json", config.to_string().as_bytes())
        .expect("write enrolling config");
    let shown = forge(&["image", "show", "enrolling.img"], dir.path());
    assert!(shown.status.success(), "{}", text(&shown.stderr));
    let details = text(&shown.stdout);
    assert!(details.contains("enrolling-stick"));
    assert!(details.contains("first-boot enrolment"));
    assert!(!details.contains(code));

    let refused = forge(
        &[
            "stick",
            "write",
            "enrolling.img",
            "--to",
            "one.img",
            "--to",
            "two.img",
            "--yes",
        ],
        dir.path(),
    );
    assert!(!refused.status.success());
    let details = text(&refused.stderr);
    assert!(details.contains("enrolling-stick"));
    assert!(!details.contains(code));
    assert!(!dir.path().join("one.img").exists());
    assert!(!dir.path().join("two.img").exists());
}

#[test]
fn a_stick_shows_its_contest_name_and_each_problem_is_listed_once() {
    let dir = TempDir::new().expect("temp dir");
    let base = support::make_image(&dir, "base.img");
    assert!(
        forge(&["profile", "new", "p.json"], dir.path())
            .status
            .success()
    );
    let built = forge(
        &[
            "image",
            "build",
            "--base",
            base.to_str().expect("utf-8 path"),
            "--out",
            "stick.img",
            "--profile",
            "p.json",
        ],
        dir.path(),
    );
    assert!(built.status.success(), "{}", text(&built.stderr));
    let shown = text(&forge(&["image", "show", "stick.img"], dir.path()).stdout);
    assert!(shown.contains("Contest:  My contest"), "{shown}");
    assert!(
        shown.contains("Computer: default-team-1 (machine 1)"),
        "{shown}"
    );

    std::fs::write(
        dir.path().join("bad.json"),
        r#"{"name":"x","settings":{"api":{"heartbeat_s":0}}}"#,
    )
    .expect("write");
    let result = forge(&["profile", "check", "bad.json"], dir.path());
    let stderr = text(&result.stderr);
    assert_eq!(stderr.matches("heartbeat interval").count(), 1, "{stderr}");
}

#[test]
fn a_wallpaper_next_to_the_profile_goes_onto_the_stick_and_a_missing_one_is_found_early() {
    let dir = TempDir::new().expect("temp dir");
    let base = support::make_image(&dir, "base.img");
    assert!(
        forge(&["profile", "new", "p.json"], dir.path())
            .status
            .success()
    );
    let mut profile: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("p.json")).expect("read"))
            .expect("json");
    profile["settings"]["branding"]["wallpaper"] = "wall.png".into();
    std::fs::write(dir.path().join("p.json"), profile.to_string()).expect("write");

    // The picture is not there yet: the check says so before anything is built.
    let missing = forge(&["profile", "check", "p.json"], dir.path());
    assert_eq!(missing.status.code(), Some(1));
    assert!(
        text(&missing.stderr).contains("wallpaper"),
        "{}",
        text(&missing.stderr)
    );

    std::fs::write(dir.path().join("wall.png"), b"\x89PNG picture").expect("picture");
    let checked = forge(&["profile", "check", "p.json"], dir.path());
    assert!(checked.status.success(), "{}", text(&checked.stderr));
    assert!(
        text(&checked.stderr).contains("warning: No server address"),
        "an empty server address is only a warning: {}",
        text(&checked.stderr)
    );

    let built = forge(
        &[
            "image",
            "build",
            "--base",
            base.to_str().expect("utf-8 path"),
            "--out",
            "stick.img",
            "--profile",
            "p.json",
        ],
        dir.path(),
    );
    assert!(built.status.success(), "{}", text(&built.stderr));
    let shown = text(&forge(&["image", "show", "stick.img"], dir.path()).stdout);
    assert!(shown.contains("Wallpaper: wall.png"), "{shown}");
    assert_eq!(
        ck_image::read_file(&dir.path().join("stick.img"), "ck/wall.png").expect("on the stick"),
        b"\x89PNG picture"
    );
}

#[test]
fn a_built_stick_can_be_written_to_a_file_and_still_shows_its_settings() {
    let dir = TempDir::new().expect("temp dir");
    let base = support::make_image(&dir, "base.img");
    assert!(
        forge(&["profile", "new", "p.json"], dir.path())
            .status
            .success()
    );
    let built = forge(
        &[
            "image",
            "build",
            "--base",
            base.to_str().expect("utf-8 path"),
            "--out",
            "stick.img",
            "--profile",
            "p.json",
        ],
        dir.path(),
    );
    assert!(built.status.success(), "{}", text(&built.stderr));

    let written = forge(
        &["stick", "write", "stick.img", "--to", "copy.img"],
        dir.path(),
    );
    assert!(written.status.success(), "{}", text(&written.stderr));
    assert!(text(&written.stdout).contains("Read back and checked"));

    let original = text(&forge(&["image", "show", "stick.img"], dir.path()).stdout);
    let copy = text(&forge(&["image", "show", "copy.img"], dir.path()).stdout);
    assert_eq!(original, copy);
}

#[test]
fn a_disk_or_a_file_is_required() {
    let dir = TempDir::new().expect("temp dir");
    let none = forge(&["stick", "write", "stick.img"], dir.path());
    assert_eq!(none.status.code(), Some(2));
}

#[test]
fn the_progress_file_ends_with_the_hash_or_with_the_reason_for_a_failure() {
    let dir = TempDir::new().expect("temp dir");
    std::fs::write(dir.path().join("a.img"), vec![7_u8; 4096]).expect("image");

    let done = forge(
        &[
            "stick",
            "write",
            "a.img",
            "--to",
            "b.img",
            "--progress-file",
            "p.json",
        ],
        dir.path(),
    );
    assert!(done.status.success(), "{}", text(&done.stderr));
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("p.json")).expect("progress"))
            .expect("json");
    assert_eq!(state["state"], "done");
    assert_eq!(state["sha256"].as_str().map(str::len), Some(64));

    let failed = forge(
        &[
            "stick",
            "write",
            "missing.img",
            "--to",
            "c.img",
            "--progress-file",
            "q.json",
        ],
        dir.path(),
    );
    assert!(!failed.status.success());
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("q.json")).expect("progress"))
            .expect("json");
    assert_eq!(state["state"], "error");
    assert!(
        state["message"]
            .as_str()
            .unwrap_or("")
            .contains("missing.img")
    );
}

#[test]
fn several_files_are_written_at_once() {
    let dir = TempDir::new().expect("temp dir");
    let image = vec![3_u8; 3 * 1024 * 1024 + 100];
    std::fs::write(dir.path().join("a.img"), &image).expect("image");

    let done = forge(
        &["stick", "write", "a.img", "--to", "b.img", "--to", "c.img"],
        dir.path(),
    );
    assert!(done.status.success(), "{}", text(&done.stderr));
    let out = text(&done.stdout);
    assert!(
        out.contains("to b.img") && out.contains("to c.img"),
        "{out}"
    );
    assert!(out.contains("Read back and checked"), "{out}");
    for name in ["b.img", "c.img"] {
        let written = std::fs::read(dir.path().join(name)).expect("written");
        assert_eq!(&written[..image.len()], &image[..]);
    }
}

#[test]
fn a_failing_stick_is_named_and_the_others_are_still_written() {
    let dir = TempDir::new().expect("temp dir");
    std::fs::write(dir.path().join("a.img"), vec![5_u8; 4096]).expect("image");

    let result = forge(
        &[
            "stick",
            "write",
            "a.img",
            "--to",
            "good.img",
            "--to",
            "no-such-folder/bad.img",
            "--progress-file",
            "p.json",
        ],
        dir.path(),
    );
    assert!(!result.status.success());
    // The window needs to know which sticks failed, so it keeps the one that was written.
    let state: serde_json::Value =
        serde_json::from_slice(&std::fs::read(dir.path().join("p.json")).expect("progress"))
            .expect("json");
    assert_eq!(state["failed"], serde_json::json!([1]));
    let message = text(&result.stderr);
    assert!(message.contains("1 of 2 sticks failed"), "{message}");
    assert!(message.contains("bad.img"), "{message}");
    assert_eq!(
        std::fs::read(dir.path().join("good.img")).expect("good"),
        vec![5_u8; 4096]
    );
}

#[test]
fn a_disk_cannot_be_given_together_with_a_file() {
    let dir = TempDir::new().expect("temp dir");
    let both = forge(
        &["stick", "write", "a.img", "--disk", "3", "--to", "b.img"],
        dir.path(),
    );
    assert_eq!(both.status.code(), Some(2));
}

#[test]
fn an_image_made_for_one_stick_is_not_written_to_several() {
    let dir = TempDir::new().expect("temp dir");
    let base = support::make_image(&dir, "base.img");
    let profile = forge(&["profile", "new", "p.json"], dir.path());
    assert!(profile.status.success(), "{}", text(&profile.stderr));
    let built = forge(
        &[
            "image",
            "build",
            "--base",
            base.to_str().expect("utf-8 path"),
            "--out",
            "stick.img",
            "--profile",
            "p.json",
        ],
        dir.path(),
    );
    assert!(built.status.success(), "{}", text(&built.stderr));

    let several = forge(
        &[
            "stick",
            "write",
            "stick.img",
            "--to",
            "a.img",
            "--to",
            "b.img",
        ],
        dir.path(),
    );
    assert!(!several.status.success());
    assert!(
        text(&several.stderr).contains("share its ID"),
        "{}",
        text(&several.stderr)
    );
    assert!(!dir.path().join("a.img").exists(), "nothing is written");

    let one = forge(
        &["stick", "write", "stick.img", "--to", "a.img"],
        dir.path(),
    );
    assert!(one.status.success(), "{}", text(&one.stderr));
}

#[test]
fn an_image_is_thin_unless_a_full_copy_is_asked_for() {
    let dir = TempDir::new().expect("temp dir");
    let base = support::make_image(&dir, "base.img");
    let base_len = std::fs::metadata(&base).expect("base").len();
    assert!(
        forge(&["profile", "new", "p.json"], dir.path())
            .status
            .success()
    );
    let build = |out: &str, extra: &[&str]| {
        let mut args = vec![
            "image",
            "build",
            "--base",
            base.to_str().expect("utf-8 path"),
            "--out",
            out,
            "--profile",
            "p.json",
        ];
        args.extend_from_slice(extra);
        forge(&args, dir.path())
    };

    let thin = build("thin.img", &[]);
    assert!(thin.status.success(), "{}", text(&thin.stderr));
    assert!(
        std::fs::metadata(dir.path().join("thin.img"))
            .expect("thin")
            .len()
            < base_len
    );
    assert!(dir.path().join("thin.img.thin.json").exists());

    let full = build("full.img", &["--full-copy"]);
    assert!(full.status.success(), "{}", text(&full.stderr));
    assert_eq!(
        std::fs::metadata(dir.path().join("full.img"))
            .expect("full")
            .len(),
        base_len
    );
    assert!(!dir.path().join("full.img.thin.json").exists());

    // Written, a thin image is a whole stick image, and shows its settings.
    let written = forge(
        &["stick", "write", "thin.img", "--to", "out.img"],
        dir.path(),
    );
    assert!(written.status.success(), "{}", text(&written.stderr));
    assert_eq!(
        std::fs::metadata(dir.path().join("out.img"))
            .expect("out")
            .len(),
        base_len
    );
    let shown = forge(&["image", "show", "out.img"], dir.path());
    assert!(shown.status.success(), "{}", text(&shown.stderr));
}

/// Two thin images of one base, made for two sticks, in a folder with the base.
fn two_sticks(dir: &TempDir) -> (std::path::PathBuf, std::path::PathBuf) {
    let base = support::make_image(dir, "base.img");
    assert!(
        forge(&["profile", "new", "p.json"], dir.path())
            .status
            .success()
    );
    for name in ["a.img", "b.img"] {
        let built = forge(
            &[
                "image",
                "build",
                "--base",
                base.to_str().expect("utf-8 path"),
                "--out",
                name,
                "--profile",
                "p.json",
            ],
            dir.path(),
        );
        assert!(built.status.success(), "{}", text(&built.stderr));
    }
    (dir.path().join("a.img"), base)
}

fn stick_of(dir: &TempDir, image: &str) -> String {
    let shown = forge(&["image", "show", image], dir.path());
    assert!(shown.status.success(), "{}", text(&shown.stderr));
    text(&shown.stdout)
        .lines()
        .find(|line| line.starts_with("Stick:"))
        .expect("a Stick line")
        .to_owned()
}

#[test]
fn several_sticks_each_with_its_own_image_are_written_together_with_their_own_identity() {
    let dir = TempDir::new().expect("temp dir");
    let (_, base) = two_sticks(&dir);
    let base_len = std::fs::metadata(&base).expect("base").len();

    let done = forge(
        &[
            "stick", "write", "a.img", "b.img", "--to", "ta.img", "--to", "tb.img",
        ],
        dir.path(),
    );
    assert!(done.status.success(), "{}", text(&done.stderr));
    assert!(
        text(&done.stdout).contains("against its own image"),
        "{}",
        text(&done.stdout)
    );
    for name in ["ta.img", "tb.img"] {
        assert_eq!(
            std::fs::metadata(dir.path().join(name)).expect(name).len(),
            base_len
        );
    }
    let (a, b) = (stick_of(&dir, "ta.img"), stick_of(&dir, "tb.img"));
    assert_ne!(a, b, "two sticks, two identities");
    assert_eq!(a, stick_of(&dir, "a.img"));
    assert_eq!(b, stick_of(&dir, "b.img"));
}

#[test]
fn images_and_sticks_that_do_not_match_are_refused_before_anything_is_written() {
    let dir = TempDir::new().expect("temp dir");
    two_sticks(&dir);
    let refused = |args: &[&str]| {
        let result = forge(args, dir.path());
        assert!(!result.status.success(), "{args:?}");
        text(&result.stderr)
    };

    let count = refused(&["stick", "write", "a.img", "b.img", "--to", "t1.img"]);
    assert!(count.contains("2 images for 1 sticks"), "{count}");
    let twice = refused(&[
        "stick", "write", "a.img", "a.img", "--to", "t1.img", "--to", "t2.img",
    ]);
    assert!(twice.contains("given twice"), "{twice}");

    // An image of another base.
    let other = TempDir::new().expect("other dir");
    let other_base = support::make_image(&other, "base.img");
    let built = forge(
        &[
            "image",
            "build",
            "--base",
            other_base.to_str().expect("utf-8 path"),
            "--out",
            dir.path().join("c.img").to_str().expect("utf-8 path"),
            "--profile",
            "p.json",
        ],
        dir.path(),
    );
    assert!(built.status.success(), "{}", text(&built.stderr));
    let mixed = refused(&[
        "stick", "write", "a.img", "c.img", "--to", "t1.img", "--to", "t2.img",
    ]);
    assert!(mixed.contains("same base"), "{mixed}");

    for name in ["t1.img", "t2.img"] {
        assert!(!dir.path().join(name).exists(), "{name} was written");
    }
}

#[test]
fn configuring_a_stick_keeps_the_files_of_the_profile() {
    let dir = TempDir::new().expect("temp dir");
    support::make_image_with_config(&dir, "base.img");
    assert!(
        forge(&["profile", "new", "p.json"], dir.path())
            .status
            .success()
    );
    let path = dir.path().join("p.json");
    let mut profile = Profile::load(&path).expect("profile");
    let handout = dir.path().join("handout.txt");
    std::fs::write(&handout, "read me").expect("handout");
    add_file(
        &path,
        &mut profile,
        &handout,
        ck_protocol::FileTarget::Desktop,
        1024,
    )
    .expect("add");
    profile.save(&path).expect("save");

    for (args, text_of_file) in [
        (
            &["image", "build", "--base", "base.img", "--out", "s.img"][..],
            "read me",
        ),
        (&["image", "configure", "s.img"][..], "read me again"),
    ] {
        std::fs::write(dir.path().join("files/handout.txt"), text_of_file).expect("copy");
        let done = forge(&[args, &["--profile", "p.json"]].concat(), dir.path());
        assert!(done.status.success(), "{}", text(&done.stderr));
        let shown = show_image(&dir.path().join("s.img")).expect("settings");
        assert_eq!(shown.settings.files.len(), 1, "{args:?}");
        let entry = &shown.settings.files[0];
        let on_stick = ck_image::read_config_file(&dir.path().join("s.img"), &entry.stored)
            .expect("stored file");
        assert_eq!(on_stick, text_of_file.as_bytes(), "{args:?}");
        assert_eq!(entry.size, on_stick.len() as u64, "{args:?}");
        assert_eq!(entry.sha256, ck_crypto::sha256_hex(&on_stick), "{args:?}");
    }
}

#[test]
fn a_stick_whose_files_cannot_be_written_leaves_the_registry() {
    let dir = TempDir::new().expect("temp dir");
    let base = support::make_image_with_config(&dir, "base.img");
    assert!(
        forge(&["profile", "new", "p.json"], dir.path())
            .status
            .success()
    );
    let path = dir.path().join("p.json");
    let mut profile = Profile::load(&path).expect("profile");
    let big = dir.path().join("big.bin");
    std::fs::write(&big, vec![1; 4 * 1024 * 1024]).expect("file");
    add_file(
        &path,
        &mut profile,
        &big,
        ck_protocol::FileTarget::Desktop,
        8 * 1024 * 1024,
    )
    .expect("add");
    profile.save(&path).expect("save");
    let build = |out: &str| {
        forge(
            &[
                "image",
                "build",
                "--base",
                "base.img",
                "--out",
                out,
                "--profile",
                "p.json",
            ],
            dir.path(),
        )
    };
    let first = build("a.img");
    assert!(first.status.success(), "{}", text(&first.stderr));
    let registry = dir.path().join("ck-registry.json");
    let before = std::fs::read_to_string(&registry).expect("registry");

    // The room check counts the partition's size, not what a base already holds, so this makes the
    // write of the files fail after the stick is built and registered.
    ck_image::write_config_file(&base, "junk", &vec![1; 13 * 1024 * 1024]).expect("fill");
    let second = build("b.img");
    assert!(!second.status.success());
    assert!(!dir.path().join("b.img").exists());
    assert_eq!(
        std::fs::read_to_string(&registry).expect("registry"),
        before
    );
}

#[test]
fn forge_has_no_command_that_writes_a_secret_into_the_settings_file() {
    // A stick whose config.json holds its secret lets anyone with the stick read it. Sticks are
    // enrolled with the Hub at first boot instead (the window), so the command is gone.
    let dir = TempDir::new().expect("temp dir");
    let base = support::make_image(&dir, "base.img");
    assert!(
        forge(&["profile", "new", "p.json"], dir.path())
            .status
            .success()
    );
    let result = Command::new(env!("CARGO_BIN_EXE_ck-forge"))
        .args(["image", "build", "--base"])
        .arg(&base)
        .args(["--out", "stick.img", "--profile", "p.json"])
        .current_dir(dir.path())
        .output()
        .expect("run ck-forge");
    assert!(!result.status.success());
    assert!(!dir.path().join("stick.img").exists());
    assert!(!dir.path().join("ck-registry.json").exists());
    let help = text(&forge(&["image", "--help"], dir.path()).stdout);
    assert!(!help.contains("build"), "{help}");
}

#[test]
fn stick_check_passes_on_matching_image_and_fails_on_tampered_root() {
    use std::fs::OpenOptions;
    use std::io::{Read, Seek, SeekFrom, Write};

    use ck_image::SECTOR_SIZE;

    let dir = TempDir::new().expect("temp dir");
    let base = support::make_image_with_config(&dir, "base.img");
    // Rename the third GPT partition ("root") to "CKROOT" and rewrite the GPT checksums.
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&base)
        .expect("open base");
    let mut entries = vec![0_u8; 128 * 128];
    f.seek(SeekFrom::Start(2 * SECTOR_SIZE)).expect("seek");
    f.read_exact(&mut entries).expect("read entries");
    let entry = &mut entries[2 * 128..3 * 128];
    entry[56..128].fill(0);
    for (i, unit) in "CKROOT".encode_utf16().enumerate() {
        entry[56 + i * 2..58 + i * 2].copy_from_slice(&unit.to_le_bytes());
    }
    let mut header = [0_u8; 92];
    f.seek(SeekFrom::Start(SECTOR_SIZE)).expect("seek");
    f.read_exact(&mut header).expect("read header");
    header[88..92].copy_from_slice(&crc32fast::hash(&entries).to_le_bytes());
    header[16..20].fill(0);
    let crc = crc32fast::hash(&header);
    header[16..20].copy_from_slice(&crc.to_le_bytes());
    f.seek(SeekFrom::Start(SECTOR_SIZE)).expect("seek");
    f.write_all(&header).expect("write header");
    f.seek(SeekFrom::Start(2 * SECTOR_SIZE)).expect("seek");
    f.write_all(&entries).expect("write entries");
    drop(f);

    let root_start =
        u64::from_le_bytes(entries[2 * 128 + 32..2 * 128 + 40].try_into().expect("u64"))
            * SECTOR_SIZE;
    let stick = dir.path().join("stick.img");
    std::fs::copy(&base, &stick).expect("copy");

    let ok = forge(
        &[
            "stick",
            "check",
            "--image",
            "base.img",
            "--file",
            "stick.img",
            "--progress-file",
            "progress.json",
        ],
        dir.path(),
    );
    assert!(ok.status.success(), "{}", text(&ok.stderr));
    let out = text(&ok.stdout);
    assert!(out.contains("EFI: ok"), "{out}");
    assert!(out.contains("CKROOT: ok"), "{out}");
    assert!(out.contains("Result: OK"), "{out}");
    let progress = std::fs::read_to_string(dir.path().join("progress.json")).expect("progress");
    assert!(progress.contains(r#""state":"done""#), "{progress}");

    // Flip one byte in CKROOT on the stick.
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&stick)
        .expect("open stick");
    f.seek(SeekFrom::Start(root_start + 17)).expect("seek");
    let mut b = [0_u8; 1];
    f.read_exact(&mut b).expect("read");
    b[0] ^= 0x01;
    f.seek(SeekFrom::Start(root_start + 17)).expect("seek");
    f.write_all(&b).expect("write");
    drop(f);

    let bad = forge(
        &[
            "stick",
            "check",
            "--image",
            "base.img",
            "--file",
            "stick.img",
        ],
        dir.path(),
    );
    assert!(!bad.status.success());
    let out = text(&bad.stdout);
    assert!(out.contains("CKROOT: MISMATCH"), "{out}");
    assert!(out.contains("first difference at byte 17"), "{out}");
    assert!(text(&bad.stderr).contains("does not match"));
}

#[test]
fn a_stick_check_names_the_disk_the_admin_picked_and_reads_nothing_else() {
    let dir = TempDir::new().expect("dir");
    let image = dir.path().join("os.img");
    std::fs::write(&image, b"x").expect("image");
    let image = image.to_str().expect("utf-8 path");
    // A token without a disk number is refused by the parser.
    let no_disk = forge(
        &[
            "stick",
            "check",
            "--image",
            image,
            "--file",
            "s.img",
            "--confirmed",
            "ab12",
        ],
        dir.path(),
    );
    assert!(!no_disk.status.success());
    // No disk has this number, so it is not the one that was picked: it cannot be opened, or is refused once open, before any read.
    let other = forge(
        &[
            "stick",
            "check",
            "--image",
            image,
            "--disk",
            "4000000",
            "--confirmed",
            "ab12",
        ],
        dir.path(),
    );
    assert!(!other.status.success());
    // Where disks cannot be listed at all, the check is refused for that reason instead.
    let why = text(&other.stderr);
    assert!(
        why.contains("not the disk that was picked")
            || why.contains("could not be listed")
            || why.contains("opening"),
        "{why}"
    );
}
