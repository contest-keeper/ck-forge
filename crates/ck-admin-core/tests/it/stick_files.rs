//! Files for the contestant's Desktop or Documents: adding them to a profile, reading them for one
//! build and putting them on the stick.

use std::fs;
use std::io::{Seek, SeekFrom};
use std::path::{Path, PathBuf};

use ck_admin_core::{
    Error, Profile, ProfileFile, StickFiles, add_file, build_thin_image, copy_files,
    files_capacity, remove_file, sanitise_name, show_image,
};
use ck_protocol::{
    DocPackage, FileTarget, MAX_STICK_FILES, MAX_STICK_FILES_TOTAL_BYTES, is_valid_stick_file_name,
};
use tempfile::TempDir;

const MB: u64 = 1024 * 1024;

/// A saved profile (only its place matters) and a folder with files to add.
fn workspace() -> (TempDir, PathBuf, Profile) {
    let dir = TempDir::new().expect("temp dir");
    let path = dir.path().join("profile").join("contest-profile.json");
    fs::create_dir_all(path.parent().expect("folder")).expect("profile folder");
    (dir, path, Profile::template())
}

fn source(dir: &TempDir, name: &str, bytes: &[u8]) -> PathBuf {
    let folder = dir.path().join("source");
    fs::create_dir_all(&folder).expect("source folder");
    let path = folder.join(name);
    fs::write(&path, bytes).expect("source file");
    path
}

fn add(
    dir: &TempDir,
    path: &Path,
    profile: &mut Profile,
    name: &str,
    bytes: &[u8],
) -> Result<String, Error> {
    let file = source(dir, name, bytes);
    add_file(
        path,
        profile,
        &file,
        FileTarget::Desktop,
        MAX_STICK_FILES_TOTAL_BYTES,
    )
}

#[test]
fn a_name_is_made_safe_and_never_comes_out_wrong() {
    for (raw, safe) in [
        ("handout.pdf", "handout.pdf"),
        ("Problem set 1.pdf", "Problem set 1.pdf"),
        ("C:\\data\\in.txt", "in.txt"),
        ("../../etc/passwd", "passwd"),
        ("a:b*c?.txt", "a_b_c_.txt"),
        (".bashrc", "bashrc"),
        ("  spaced.txt. ", "spaced.txt"),
        ("CON.txt", "_CON.txt"),
        ("run.desktop", "run.desktop.txt"),
        ("a\nb.txt", "a_b.txt"),
        ("a\u{202e}fdp.exe", "a_fdp.exe"),
    ] {
        assert_eq!(sanitise_name(raw), safe, "{raw:?}");
    }
    for empty in ["", ".", "..", "...", "/", "\\", " "] {
        assert_eq!(sanitise_name(empty), "", "{empty:?}");
    }
    let long = format!("{}.pdf", "x".repeat(300));
    let cut = sanitise_name(&long);
    assert!(
        cut.len() <= 100
            && cut.to_ascii_lowercase().ends_with(".pdf")
            && is_valid_stick_file_name(&cut)
    );
    let wide = "é".repeat(80);
    assert!(
        is_valid_stick_file_name(&sanitise_name(&wide)),
        "cut at a character boundary"
    );
}

#[test]
fn whatever_the_text_the_name_is_empty_or_allowed() {
    let texts = (0..0x3000_u32).filter_map(char::from_u32).flat_map(|c| {
        [
            format!("a{c}b"),
            format!("{c}"),
            format!("{c}.{c}"),
            format!("{c}{c}{c}.desktop"),
        ]
    });
    for text in texts {
        let name = sanitise_name(&text);
        assert!(
            name.is_empty() || is_valid_stick_file_name(&name),
            "{text:?} became {name:?}"
        );
    }
    for reserved in [
        "con",
        "PRN",
        "Aux.tar.gz",
        "nul ",
        "com1",
        "LPT9.txt",
        " con",
    ] {
        let name = sanitise_name(reserved);
        assert!(
            is_valid_stick_file_name(&name),
            "{reserved:?} became {name:?}"
        );
    }
}

#[test]
fn a_file_is_copied_beside_the_profile_under_its_safe_name() {
    let (dir, path, mut profile) = workspace();
    let name = add(&dir, &path, &mut profile, "Handout: final?.pdf", b"%PDF").expect("add");
    assert_eq!(name, "Handout_ final_.pdf");
    assert_eq!(
        fs::read(path.parent().expect("folder").join("files").join(&name)).expect("copy"),
        b"%PDF"
    );
    assert_eq!(
        profile.files,
        [ProfileFile {
            name,
            target: FileTarget::Desktop
        }]
    );
}

#[test]
fn a_repeated_name_a_folder_or_too_much_is_refused_and_nothing_is_added() {
    let (dir, path, mut profile) = workspace();
    add(&dir, &path, &mut profile, "a.txt", b"x").expect("first");
    assert!(matches!(
        add(&dir, &path, &mut profile, "A.TXT", b"y"),
        Err(Error::Files(_))
    ));

    let folder = dir.path().join("source").join("sub");
    fs::create_dir_all(&folder).expect("folder");
    let refused = add_file(&path, &mut profile, &folder, FileTarget::Desktop, MB);
    assert!(matches!(refused, Err(Error::Files(_))));
    assert!(
        add_file(
            &path,
            &mut profile,
            &dir.path().join("none"),
            FileTarget::Desktop,
            MB
        )
        .is_err()
    );

    let big = source(&dir, "big.bin", &vec![0; 2048]);
    assert!(matches!(
        add_file(&path, &mut profile, &big, FileTarget::Documents, 2000),
        Err(Error::Files(_))
    ));
    assert_eq!(profile.files.len(), 1);
    let copies = fs::read_dir(path.parent().expect("folder").join("files"))
        .expect("files folder")
        .count();
    assert_eq!(copies, 1, "a refused file leaves no copy behind");
}

#[test]
fn the_limit_counts_the_files_already_added() {
    let (dir, path, mut profile) = workspace();
    let first = source(&dir, "one.bin", &[0; 600]);
    add_file(&path, &mut profile, &first, FileTarget::Desktop, 1000).expect("fits");
    let second = source(&dir, "two.bin", &[0; 600]);
    assert!(add_file(&path, &mut profile, &second, FileTarget::Desktop, 1000).is_err());
}

#[test]
fn at_most_the_allowed_number_of_files() {
    let (dir, path, mut profile) = workspace();
    for number in 0..MAX_STICK_FILES {
        add(&dir, &path, &mut profile, &format!("f{number}.txt"), b"x").expect("add");
    }
    assert!(add(&dir, &path, &mut profile, "one-more.txt", b"x").is_err());
}

#[test]
fn removing_a_file_deletes_its_copy_and_a_second_removal_is_harmless() {
    let (dir, path, mut profile) = workspace();
    let name = add(&dir, &path, &mut profile, "a.txt", b"x").expect("add");
    let copy = path.parent().expect("folder").join("files").join(&name);
    remove_file(&path, &mut profile, &name).expect("remove");
    assert!(profile.files.is_empty() && !copy.exists());
    remove_file(&path, &mut profile, &name).expect("again");
}

#[test]
fn the_files_follow_a_profile_saved_somewhere_else() {
    let (dir, path, mut profile) = workspace();
    add(&dir, &path, &mut profile, "a.txt", b"x").expect("add");
    let elsewhere = dir.path().join("other").join("contest-profile.json");
    copy_files(&path, &elsewhere, &profile.files).expect("copy");
    assert_eq!(
        fs::read(dir.path().join("other/files/a.txt")).expect("copied"),
        b"x"
    );
    copy_files(&path, &path, &profile.files).expect("same folder is a no-op");
    copy_files(&path, &elsewhere, &profile.files).expect("the same file again is fine");

    // Another profile's file of the same name is never replaced.
    fs::write(dir.path().join("other/files/a.txt"), b"theirs").expect("theirs");
    assert!(matches!(
        copy_files(&path, &elsewhere, &profile.files),
        Err(Error::Files(_))
    ));
    assert_eq!(
        fs::read(dir.path().join("other/files/a.txt")).expect("kept"),
        b"theirs"
    );
}

#[test]
fn reading_hashes_the_bytes_and_numbers_the_stored_names() {
    let (dir, path, mut profile) = workspace();
    add(&dir, &path, &mut profile, "a.txt", b"first").expect("add");
    let second = source(&dir, "b.txt", b"second one");
    add_file(&path, &mut profile, &second, FileTarget::Documents, MB).expect("add");

    let files = StickFiles::read(&path, &profile, MB).expect("read");
    let entries = files.entries();
    assert_eq!(entries.len(), 2);
    assert_eq!((entries[0].stored.as_str(), entries[0].size), ("file-1", 5));
    assert_eq!(
        (entries[1].stored.as_str(), entries[1].target),
        ("file-2", FileTarget::Documents)
    );
    assert_eq!(entries[0].sha256, ck_crypto::sha256_hex(b"first"));
    assert_eq!(files.total_bytes(), 15);

    // What is read now is what is hashed: a file changed after it was added gives its new hash.
    let copy = path.parent().expect("folder").join("files/a.txt");
    fs::write(&copy, b"changed").expect("edit");
    let again = StickFiles::read(&path, &profile, MB).expect("read");
    assert_eq!(again.entries()[0].sha256, ck_crypto::sha256_hex(b"changed"));
    assert!(
        profile.settings.files.is_empty(),
        "the profile is not changed by reading"
    );
    again.list_in(&mut profile);
    assert_eq!(profile.settings.files, again.entries());
}

#[test]
fn a_profile_edited_by_hand_cannot_name_a_file_outside_its_folder() {
    let (dir, path, mut profile) = workspace();
    fs::write(dir.path().join("secret.txt"), "not for sticks").expect("secret");
    for name in [
        "../secret.txt",
        "..\\secret.txt",
        "sub/secret.txt",
        ".hidden",
        "x.desktop",
        "C:x",
    ] {
        profile.files = vec![ProfileFile {
            name: name.to_owned(),
            target: FileTarget::Desktop,
        }];
        assert!(
            matches!(StickFiles::read(&path, &profile, MB), Err(Error::Files(_))),
            "{name:?}"
        );
    }
}

#[test]
fn a_missing_file_a_folder_in_its_place_or_too_many_bytes_stop_the_build() {
    let (dir, path, mut profile) = workspace();
    let name = add(&dir, &path, &mut profile, "a.txt", &[1; 100]).expect("add");
    let copy = path.parent().expect("folder").join("files").join(&name);

    assert!(
        StickFiles::read(&path, &profile, 99).is_err(),
        "over the limit"
    );
    fs::remove_file(&copy).expect("remove");
    assert!(StickFiles::read(&path, &profile, MB).is_err(), "missing");
    fs::create_dir(&copy).expect("folder");
    assert!(StickFiles::read(&path, &profile, MB).is_err(), "a folder");

    profile.files = (0..=MAX_STICK_FILES)
        .map(|n| ProfileFile {
            name: format!("f{n}.txt"),
            target: FileTarget::Desktop,
        })
        .collect();
    assert!(StickFiles::read(&path, &profile, MB).is_err(), "too many");
}

#[test]
fn the_room_is_what_the_config_partition_has_left() {
    let dir = TempDir::new().expect("temp dir");
    let with = crate::support::make_image_with_config(&dir, "with.img");
    let without = crate::support::make_image(&dir, "without.img");
    // 16 MiB partition, less the reserve, never more than the protocol allows.
    assert_eq!(
        files_capacity(&with, 0).expect("room"),
        MAX_STICK_FILES_TOTAL_BYTES
    );
    assert_eq!(files_capacity(&with, 5 * MB).expect("room"), 10 * MB);
    assert_eq!(files_capacity(&with, 100 * MB).expect("room"), 0);
    assert_eq!(files_capacity(&without, 0).expect("room"), 0);
}

#[test]
fn an_image_that_cannot_carry_the_files_is_refused_before_it_is_made() {
    let dir = TempDir::new().expect("temp dir");
    let (workdir, path, mut profile) = workspace();
    add(
        &workdir,
        &path,
        &mut profile,
        "a.txt",
        &vec![1; 3 * 1024 * 1024],
    )
    .expect("add");
    let files = StickFiles::read(&path, &profile, MAX_STICK_FILES_TOTAL_BYTES).expect("read");

    let old = crate::support::make_image(&dir, "old.img");
    assert!(matches!(files.check_fits(&old, 0), Err(Error::Files(_))));
    assert!(matches!(files.write_to(&old), Err(Error::Files(_))));

    let base = crate::support::make_image_with_config(&dir, "base.img");
    files.check_fits(&base, 0).expect("fits");
    assert!(
        matches!(files.check_fits(&base, 14 * MB), Err(Error::Files(_))),
        "the wallpaper takes the room"
    );
    StickFiles::default()
        .check_fits(&old, 0)
        .expect("no files fit anywhere");
    StickFiles::default()
        .write_to(&old)
        .expect("no files, nothing to write");
}

#[test]
fn the_bytes_go_to_the_config_partition_under_generated_names_and_old_ones_are_emptied() {
    let dir = TempDir::new().expect("temp dir");
    let image = crate::support::make_image_with_config(&dir, "stick.img");
    let (workdir, path, mut profile) = workspace();
    add(&workdir, &path, &mut profile, "Notes: one.txt", b"first").expect("add");
    add(&workdir, &path, &mut profile, "two.txt", b"second").expect("add");
    let two = StickFiles::read(&path, &profile, MB).expect("read");
    two.write_to(&image).expect("write");
    assert_eq!(
        ck_image::read_config_file(&image, "file-1").expect("file-1"),
        b"first"
    );
    assert_eq!(
        ck_image::read_config_file(&image, "file-2").expect("file-2"),
        b"second"
    );
    assert!(
        ck_image::read_config_file(&image, "Notes_ one.txt").is_err(),
        "never the display name"
    );

    remove_file(&path, &mut profile, "two.txt").expect("remove");
    let one = StickFiles::read(&path, &profile, MB).expect("read");
    one.write_to(&image).expect("write again");
    assert_eq!(
        ck_image::read_config_file(&image, "file-1").expect("file-1"),
        b"first"
    );
    assert_eq!(
        ck_image::read_config_file(&image, "file-2").expect("emptied"),
        b""
    );
}

#[test]
fn the_settings_that_are_written_and_signed_list_the_files_that_are_on_the_stick() {
    let dir = TempDir::new().expect("temp dir");
    let base = crate::support::make_image_with_config(&dir, "base.img");
    let out = dir.path().join("stick.img");
    let (workdir, path, mut profile) = workspace();
    add(
        &workdir,
        &path,
        &mut profile,
        "handout.pdf",
        b"%PDF handout",
    )
    .expect("add");
    let files = StickFiles::read(&path, &profile, MAX_STICK_FILES_TOTAL_BYTES).expect("read");
    files.check_fits(&base, 0).expect("fits");
    files.list_in(&mut profile);

    let built = build_thin_image(
        &base,
        &out,
        &profile,
        None,
        &dir.path().join("registry.json"),
        "2026-11-10T15:22".parse().expect("time"),
        None,
        |_, _| {},
    )
    .expect("build");
    files.write_to(&out).expect("write files");

    let listed = &show_image(&out).expect("settings").settings.files;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed, files.entries());
    assert_eq!(built.config.settings.files, files.entries());
    let on_stick = ck_image::read_config_file(&out, &listed[0].stored).expect("stored file");
    assert_eq!(on_stick.len() as u64, listed[0].size);
    assert_eq!(ck_crypto::sha256_hex(&on_stick), listed[0].sha256);
    assert_eq!(built.config.validate().len(), 0);
}

#[test]
fn a_profile_without_files_writes_the_same_settings_as_before() {
    let profile = Profile::template();
    let text = serde_json::to_string(&profile).expect("json");
    assert!(!text.contains("\"files\""));
    assert!(
        !serde_json::to_string(&profile.stick_settings())
            .expect("json")
            .contains("files")
    );
}

#[test]
fn removing_or_copying_a_hand_edited_name_never_leaves_the_files_folder() {
    let (dir, path, mut profile) = workspace();
    let secret = dir.path().join("secret.txt");
    fs::write(&secret, "not mine").expect("secret");
    // `files/../../secret.txt` is the secret from the profile's `files` folder, which has to exist
    // for that path to lead there.
    fs::create_dir(path.with_file_name("files")).expect("files folder");
    remove_file(&path, &mut profile, "../../secret.txt").expect("refused quietly");
    assert!(secret.exists());

    let bad = vec![ProfileFile {
        name: "../../secret.txt".to_owned(),
        target: FileTarget::Desktop,
    }];
    let elsewhere = dir.path().join("other").join("contest-profile.json");
    assert!(matches!(
        copy_files(&path, &elsewhere, &bad),
        Err(Error::Files(_))
    ));
    assert!(!dir.path().join("other").join("secret.txt").exists());
}

#[test]
fn a_stale_list_in_the_settings_is_cleared_when_the_profile_has_no_files() {
    let (dir, path, mut profile) = workspace();
    add(&dir, &path, &mut profile, "a.txt", b"x").expect("add");
    let base = crate::support::make_image_with_config(&dir, "base.img");
    let files = StickFiles::prepare(&path, &mut profile, &base, 0).expect("prepare");
    assert_eq!(profile.settings.files.len(), 1);
    assert_eq!(files.entries().len(), 1);

    profile.files.clear();
    profile.settings.docs.push(DocPackage {
        name: "old-notes".into(),
        file: "old-notes.tar.zst".into(),
        sha256: ck_crypto::sha256_hex(b"old"),
        size: 3,
    });
    let none = StickFiles::prepare(&path, &mut profile, &base, 0).expect("prepare");
    assert!(none.is_empty() && profile.settings.files.is_empty());
    assert_eq!(profile.settings.docs, Vec::<DocPackage>::new());
}

#[test]
fn a_linked_files_folder_is_never_followed() {
    let (dir, path, mut profile) = workspace();
    let outside = dir.path().join("outside");
    fs::create_dir(&outside).expect("outside");
    fs::write(outside.join("a.txt"), "not mine").expect("outside file");
    let files = path.with_file_name("files");
    #[cfg(unix)]
    std::os::unix::fs::symlink(&outside, &files).expect("link");
    // A junction is the link Windows lets anyone make.
    #[cfg(windows)]
    assert!(
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .args([&files, &outside])
            .status()
            .expect("mklink")
            .success()
    );
    profile.files.push(ProfileFile {
        name: "a.txt".to_owned(),
        target: FileTarget::Desktop,
    });
    let elsewhere = dir.path().join("other").join("contest-profile.json");
    assert!(matches!(
        copy_files(&path, &elsewhere, &profile.files),
        Err(Error::Files(_))
    ));
    assert!(matches!(
        StickFiles::read(&path, &profile, MB),
        Err(Error::Files(_))
    ));
    assert!(matches!(
        remove_file(&path, &mut profile, "a.txt"),
        Err(Error::Files(_))
    ));
    assert_eq!(fs::read(outside.join("a.txt")).expect("kept"), b"not mine");
}

#[test]
fn a_copy_that_another_profile_uses_is_kept() {
    let (dir, path, mut first) = workspace();
    add(&dir, &path, &mut first, "a.txt", b"x").expect("add");
    first.save(&path).expect("first");
    // "Save as" in the same folder.
    let other = path.with_file_name("other.json");
    let mut second = first.clone();
    second.save(&other).expect("second");
    // Nothing limits a profile's size, so a large one still counts.
    let mut large = fs::read(&path).expect("first");
    large.extend(vec![b' '; 2 * 1024 * 1024]);
    fs::write(&path, large).expect("large");
    let copy = path.with_file_name("files").join("a.txt");

    remove_file(&other, &mut second, "a.txt").expect("remove");
    second.save(&other).expect("second");
    assert_eq!(second.files.len(), 0);
    assert_eq!(fs::read(&copy).expect("the first profile's file"), b"x");

    assert!(add(&dir, &other, &mut second, "a.txt", b"y").is_err());
    assert_eq!(fs::read(&copy).expect("never replaced"), b"x");
    add(&dir, &other, &mut second, "a.txt", b"x").expect("the same file again");
    remove_file(&other, &mut second, "a.txt").expect("remove");

    // The last profile that lists it takes the copy along.
    remove_file(&path, &mut first, "a.txt").expect("remove");
    assert!(!copy.exists());
}

#[test]
fn a_new_set_of_files_fits_where_the_old_one_was() {
    let dir = TempDir::new().expect("temp dir");
    let image = crate::support::make_image_with_config(&dir, "stick.img");
    let (workdir, path, mut profile) = workspace();
    let size = |megabytes: u64| vec![1; usize::try_from(megabytes * MB).expect("fits")];
    add(&workdir, &path, &mut profile, "small.bin", &size(1)).expect("add");
    add(&workdir, &path, &mut profile, "large.bin", &size(9)).expect("add");
    StickFiles::read(&path, &profile, MAX_STICK_FILES_TOTAL_BYTES)
        .expect("read")
        .write_to(&image)
        .expect("first set");

    for name in ["small.bin", "large.bin"] {
        remove_file(&path, &mut profile, name).expect("remove");
    }
    add(&workdir, &path, &mut profile, "new.bin", &size(10)).expect("add");
    StickFiles::read(&path, &profile, MAX_STICK_FILES_TOTAL_BYTES)
        .expect("read")
        .write_to(&image)
        .expect("second set");
    // ck-image's reader stops at 4 MiB, so the size is read through the FAT volume itself.
    assert_eq!(config_file_len(&image, "file-1"), 10 * MB);
}

fn config_file_len(image: &Path, name: &str) -> u64 {
    let mut file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(image)
        .expect("open image");
    let partitions = ck_image::read_partitions(&mut file).expect("partitions");
    let config = ck_image::find_config(&partitions).expect("config partition");
    let slice =
        fscommon::StreamSlice::new(file, config.start_byte(), config.end_byte()).expect("slice");
    let volume = fatfs::FileSystem::new(slice, fatfs::FsOptions::new()).expect("volume");
    let mut file = volume.root_dir().open_file(name).expect("file");
    file.seek(SeekFrom::End(0)).expect("end")
}

// Windows does not allow a backslash in a file name.
#[cfg(unix)]
#[test]
fn a_backslash_in_a_file_name_is_not_a_folder() {
    let (dir, path, mut profile) = workspace();
    add(&dir, &path, &mut profile, "b.txt", b"x").expect("add");
    let name = add(&dir, &path, &mut profile, "a\\b.txt", b"y").expect("add");
    assert_eq!(name, "a_b.txt");
}
