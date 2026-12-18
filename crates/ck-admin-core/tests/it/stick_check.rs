use std::fs::{self, File, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use ck_admin_core::{
    AlignedDisk, CheckStage, EfiCheck, PartitionCheck, check_stick, check_stick_readers,
    check_stick_verified,
};
use ck_image::{Guid, SECTOR_SIZE};
use fatfs::{FatType, FileSystem, FormatVolumeOptions, FsOptions};
use fscommon::StreamSlice;
use tempfile::TempDir;

use crate::support::StrictDevice;

const MIB: u64 = 1024 * 1024;
const EFI_FIRST: u64 = 2048;
const EFI_LEN: u64 = 34 * MIB;
const EFI_LAST: u64 = EFI_FIRST + EFI_LEN / SECTOR_SIZE - 1;
const CFG_FIRST: u64 = EFI_LAST + 1;
const CFG_LEN: u64 = 2 * MIB;
const CFG_LAST: u64 = CFG_FIRST + CFG_LEN / SECTOR_SIZE - 1;
const ROOT_FIRST: u64 = CFG_LAST + 1;
const ROOT_LEN: u64 = 512 * 1024;
const ROOT_LAST: u64 = ROOT_FIRST + ROOT_LEN / SECTOR_SIZE - 1;
const VERITY_FIRST: u64 = ROOT_LAST + 1;
const VERITY_LEN: u64 = 256 * 1024;
const VERITY_LAST: u64 = VERITY_FIRST + VERITY_LEN / SECTOR_SIZE - 1;
const STATE_FIRST: u64 = VERITY_LAST + 1;
const STATE_LEN: u64 = 256 * 1024;
const STATE_LAST: u64 = STATE_FIRST + STATE_LEN / SECTOR_SIZE - 1;
const IMAGE_SIZE: u64 = (STATE_LAST + 1 + 64) * SECTOR_SIZE;

#[derive(Clone, Copy)]
struct PartSpec<'a> {
    guid: Guid,
    unique: u8,
    first: u64,
    last: u64,
    name: &'a str,
}

fn default_parts() -> Vec<PartSpec<'static>> {
    vec![
        PartSpec {
            guid: Guid::EFI_SYSTEM,
            unique: 1,
            first: EFI_FIRST,
            last: EFI_LAST,
            name: "",
        },
        PartSpec {
            guid: Guid::BASIC_DATA,
            unique: 2,
            first: CFG_FIRST,
            last: CFG_LAST,
            name: "CKCONFIG",
        },
        PartSpec {
            guid: Guid::LINUX_FILESYSTEM,
            unique: 3,
            first: ROOT_FIRST,
            last: ROOT_LAST,
            name: "CKROOT",
        },
        PartSpec {
            guid: Guid::LINUX_FILESYSTEM,
            unique: 4,
            first: VERITY_FIRST,
            last: VERITY_LAST,
            name: "CKVERITY",
        },
        PartSpec {
            guid: Guid::LINUX_FILESYSTEM,
            unique: 5,
            first: STATE_FIRST,
            last: STATE_LAST,
            name: "CKSTATE",
        },
    ]
}

fn write_gpt(file: &mut File, parts: &[PartSpec<'_>]) {
    let mut entries = vec![0_u8; 128 * 128];
    for (index, part) in parts.iter().enumerate() {
        let entry = &mut entries[index * 128..(index + 1) * 128];
        entry[..16].copy_from_slice(&part.guid.to_disk_bytes());
        entry[16..32].copy_from_slice(&[part.unique; 16]);
        entry[32..40].copy_from_slice(&part.first.to_le_bytes());
        entry[40..48].copy_from_slice(&part.last.to_le_bytes());
        for (i, unit) in part.name.encode_utf16().enumerate() {
            entry[56 + i * 2..58 + i * 2].copy_from_slice(&unit.to_le_bytes());
        }
    }
    let mut header = [0_u8; 92];
    header[..8].copy_from_slice(b"EFI PART");
    header[8..12].copy_from_slice(&0x0001_0000_u32.to_le_bytes());
    header[12..16].copy_from_slice(&92_u32.to_le_bytes());
    header[24..32].copy_from_slice(&1_u64.to_le_bytes());
    header[72..80].copy_from_slice(&2_u64.to_le_bytes());
    header[80..84].copy_from_slice(&128_u32.to_le_bytes());
    header[84..88].copy_from_slice(&128_u32.to_le_bytes());
    header[88..92].copy_from_slice(&crc32fast::hash(&entries).to_le_bytes());
    let crc = crc32fast::hash(&header);
    header[16..20].copy_from_slice(&crc.to_le_bytes());
    file.seek(SeekFrom::Start(SECTOR_SIZE)).expect("seek");
    file.write_all(&header).expect("header");
    file.seek(SeekFrom::Start(2 * SECTOR_SIZE)).expect("seek");
    file.write_all(&entries).expect("entries");
}

fn fill_pattern(file: &mut File, start_sector: u64, len: u64, seed: u8) {
    let data: Vec<u8> = (0..usize::try_from(len).expect("len"))
        .map(|i| seed.wrapping_add(u8::try_from(i % 251).expect("mod")))
        .collect();
    file.seek(SeekFrom::Start(start_sector * SECTOR_SIZE))
        .expect("seek");
    file.write_all(&data).expect("write");
}

fn write_efi_file(path: &Path, rel: &str, content: &[u8]) {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .expect("open");
    let slice = StreamSlice::new(file, EFI_FIRST * SECTOR_SIZE, (EFI_LAST + 1) * SECTOR_SIZE)
        .expect("slice");
    let fs = FileSystem::new(slice, FsOptions::new()).expect("fs");
    let mut dir = fs.root_dir();
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_some() {
            dir = dir.create_dir(part).expect("create dir");
        } else {
            let mut f = dir.create_file(part).expect("create file");
            f.truncate().expect("truncate");
            f.write_all(content).expect("write");
            f.flush().expect("flush");
        }
    }
    drop(dir);
    fs.unmount().expect("unmount");
}

fn remove_efi_file(path: &Path, rel: &str) {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .expect("open");
    let slice = StreamSlice::new(file, EFI_FIRST * SECTOR_SIZE, (EFI_LAST + 1) * SECTOR_SIZE)
        .expect("slice");
    let fs = FileSystem::new(slice, FsOptions::new()).expect("fs");
    let mut dir = fs.root_dir();
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        if parts.peek().is_some() {
            dir = dir.open_dir(part).expect("open dir");
        } else {
            dir.remove(part).expect("remove");
        }
    }
    drop(dir);
    fs.unmount().expect("unmount");
}

fn make_image(dir: &TempDir, name: &str) -> PathBuf {
    let path = dir.path().join(name);
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("create");
    file.set_len(IMAGE_SIZE).expect("set_len");
    write_gpt(&mut file, &default_parts());

    let slice = StreamSlice::new(
        file.try_clone().expect("clone"),
        EFI_FIRST * SECTOR_SIZE,
        (EFI_LAST + 1) * SECTOR_SIZE,
    )
    .expect("slice");
    fatfs::format_volume(
        slice,
        FormatVolumeOptions::new()
            .fat_type(FatType::Fat32)
            .volume_label(*b"EFI        "),
    )
    .expect("format EFI");

    fill_pattern(&mut file, CFG_FIRST, CFG_LEN, 0x10);
    fill_pattern(&mut file, ROOT_FIRST, ROOT_LEN, 0x20);
    fill_pattern(&mut file, VERITY_FIRST, VERITY_LEN, 0x30);
    fill_pattern(&mut file, STATE_FIRST, STATE_LEN, 0x40);
    drop(file);

    write_efi_file(&path, "EFI/BOOT/BOOTX64.EFI", b"signed-shim-binary");
    write_efi_file(&path, "boot/grub/grub.cfg", b"set ck_roothash=abc123\n");
    path
}

fn flip_byte(path: &Path, offset: u64) {
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .expect("open");
    file.seek(SeekFrom::Start(offset)).expect("seek");
    let mut b = [0_u8; 1];
    std::io::Read::read_exact(&mut file, &mut b).expect("read");
    b[0] ^= 0xFF;
    file.seek(SeekFrom::Start(offset)).expect("seek");
    file.write_all(&b).expect("write");
}

#[test]
fn identical_image_passes_and_reports_progress() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");
    let stick = dir.path().join("stick.img");
    fs::copy(&base, &stick).expect("copy");

    let mut stages = Vec::new();
    let mut last_done = 0;
    let report = check_stick(&base, &stick, |p| {
        if stages.last() != Some(&p.stage) {
            stages.push(p.stage);
        }
        assert!(p.done >= last_done);
        assert_eq!(p.total, ROOT_LEN + VERITY_LEN);
        last_done = p.done;
    })
    .expect("check");

    assert!(report.is_ok(), "{report:?}");
    assert_eq!(
        report.efi,
        EfiCheck::Ok {
            files: 2,
            ignored: Vec::new()
        }
    );
    assert!(matches!(report.root, PartitionCheck::Ok { bytes, .. } if bytes == ROOT_LEN));
    assert!(matches!(
        report.verity,
        Some(PartitionCheck::Ok { bytes, .. }) if bytes == VERITY_LEN
    ));
    assert_eq!(
        stages,
        vec![CheckStage::Efi, CheckStage::Root, CheckStage::Verity]
    );
    assert_eq!(last_done, ROOT_LEN + VERITY_LEN);
}

#[test]
fn modified_ckstate_ckconfig_grown_gpt_and_trailing_space_pass() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");
    let stick = dir.path().join("stick.img");
    fs::copy(&base, &stick).expect("copy");

    // Grow the stick by 2 MiB and expand CKSTATE into the extra space.
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&stick)
        .expect("open");
    file.set_len(IMAGE_SIZE + 2 * MIB).expect("grow");
    let mut parts = default_parts();
    parts[4].last += MIB / SECTOR_SIZE;
    write_gpt(&mut file, &parts);
    fill_pattern(&mut file, CFG_FIRST, CFG_LEN, 0x99);
    fill_pattern(&mut file, STATE_FIRST, STATE_LEN + MIB, 0x77);
    // Write trailing unpartitioned bytes at the end.
    file.seek(SeekFrom::Start(IMAGE_SIZE + MIB)).expect("seek");
    file.write_all(&[0x55; 4096]).expect("trailing");
    drop(file);

    let report = check_stick(&base, &stick, |_| {}).expect("check");
    assert!(report.is_ok(), "{report:?}");
}

#[test]
fn flipped_byte_in_ckroot_fails_with_offset() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");
    let stick = dir.path().join("stick.img");
    fs::copy(&base, &stick).expect("copy");

    let diff_offset = 300_000_u64;
    flip_byte(&stick, ROOT_FIRST * SECTOR_SIZE + diff_offset);

    let report = check_stick(&base, &stick, |_| {}).expect("check");
    assert!(!report.is_ok());
    assert!(matches!(report.efi, EfiCheck::Ok { .. }));
    assert!(matches!(report.verity, Some(PartitionCheck::Ok { .. })));
    match report.root {
        PartitionCheck::Mismatch {
            bytes,
            first_diff,
            expected_sha256,
            actual_sha256,
        } => {
            assert_eq!(bytes, ROOT_LEN);
            assert_eq!(first_diff, diff_offset);
            assert_ne!(expected_sha256, actual_sha256);
        }
        other => panic!("expected root mismatch, got {other:?}"),
    }
}

#[test]
fn flipped_byte_in_ckverity_fails_with_offset() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");
    let stick = dir.path().join("stick.img");
    fs::copy(&base, &stick).expect("copy");

    let diff_offset = 1234_u64;
    flip_byte(&stick, VERITY_FIRST * SECTOR_SIZE + diff_offset);

    let report = check_stick(&base, &stick, |_| {}).expect("check");
    assert!(!report.is_ok());
    assert!(matches!(report.root, PartitionCheck::Ok { .. }));
    match report.verity {
        Some(PartitionCheck::Mismatch { first_diff, .. }) => assert_eq!(first_diff, diff_offset),
        other => panic!("expected verity mismatch, got {other:?}"),
    }
}

#[test]
fn efi_added_missing_and_modified_files_fail() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");
    let stick = dir.path().join("stick.img");
    fs::copy(&base, &stick).expect("copy");

    write_efi_file(&stick, "boot/grub/grub.cfg", b"set ck_roothash=fed123\n");
    write_efi_file(&stick, "EFI/BOOT/extra.efi", b"payload");
    remove_efi_file(&stick, "EFI/BOOT/BOOTX64.EFI");

    let report = check_stick(&base, &stick, |_| {}).expect("check");
    assert!(!report.is_ok());
    assert_eq!(
        report.efi,
        EfiCheck::Mismatch {
            added: vec!["EFI/BOOT/extra.efi".to_owned()],
            missing: vec!["EFI/BOOT/BOOTX64.EFI".to_owned()],
            modified: vec!["boot/grub/grub.cfg".to_owned()],
            ignored: Vec::new(),
        }
    );
}

#[test]
fn efi_raw_fat_metadata_changes_pass_when_files_match() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");
    let stick = dir.path().join("stick.img");
    fs::copy(&base, &stick).expect("copy");

    // Flip the FAT32 boot-sector dirty flag (offset 0x41) and alter the volume serial (0x43..0x47),
    // mimicking metadata changes from a normal writable mount.
    flip_byte(&stick, EFI_FIRST * SECTOR_SIZE + 0x41);
    flip_byte(&stick, EFI_FIRST * SECTOR_SIZE + 0x43);
    // Also alter unallocated bytes near the end of the EFI partition.
    flip_byte(&stick, EFI_LAST * SECTOR_SIZE + 100);

    let report = check_stick(&base, &stick, |_| {}).expect("check");
    assert!(report.is_ok(), "{report:?}");
}

#[test]
fn efi_windows_system_volume_information_is_ignored_and_noted() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");
    let stick = dir.path().join("stick.img");
    fs::copy(&base, &stick).expect("copy");

    write_efi_file(
        &stick,
        "System Volume Information/WPSettings.dat",
        b"windows-metadata",
    );

    let report = check_stick(&base, &stick, |_| {}).expect("check");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(
        report.efi,
        EfiCheck::Ok {
            files: 2,
            ignored: vec!["System Volume Information/WPSettings.dat".to_owned()],
        }
    );
}

#[test]
fn missing_or_resized_or_duplicate_partitions_fail() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");

    // Missing CKROOT and CKVERITY.
    let missing = dir.path().join("missing.img");
    fs::copy(&base, &missing).expect("copy");
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&missing)
        .expect("open");
    write_gpt(&mut f, &default_parts()[..2]);
    drop(f);
    let report = check_stick(&base, &missing, |_| {}).expect("check");
    assert!(!report.is_ok());
    assert_eq!(report.root, PartitionCheck::Missing);
    assert_eq!(report.verity, Some(PartitionCheck::Missing));

    // Missing EFI.
    let no_efi = dir.path().join("no_efi.img");
    fs::copy(&base, &no_efi).expect("copy");
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&no_efi)
        .expect("open");
    write_gpt(&mut f, &default_parts()[1..]);
    drop(f);
    let report = check_stick(&base, &no_efi, |_| {}).expect("check");
    assert!(!report.is_ok());
    assert_eq!(report.efi, EfiCheck::Missing);

    // Shorter CKROOT.
    let short_root = dir.path().join("short_root.img");
    fs::copy(&base, &short_root).expect("copy");
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&short_root)
        .expect("open");
    let mut parts = default_parts();
    parts[2].last -= 1;
    write_gpt(&mut f, &parts);
    drop(f);
    let report = check_stick(&base, &short_root, |_| {}).expect("check");
    assert!(!report.is_ok());
    assert_eq!(
        report.root,
        PartitionCheck::SizeMismatch {
            expected: ROOT_LEN,
            actual: ROOT_LEN - SECTOR_SIZE,
        }
    );

    // Duplicate CKROOT.
    let dup = dir.path().join("dup.img");
    fs::copy(&base, &dup).expect("copy");
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&dup)
        .expect("open");
    let mut parts = default_parts();
    parts[4].name = "CKROOT";
    write_gpt(&mut f, &parts);
    drop(f);
    let report = check_stick(&base, &dup, |_| {}).expect("check");
    assert!(!report.is_ok());
    assert_eq!(report.root, PartitionCheck::Duplicate { count: 2 });
}

#[test]
fn image_without_verity_passes_and_rejects_unexpected_verity() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");
    let stick = dir.path().join("stick.img");
    fs::copy(&base, &stick).expect("copy");

    // Strip CKVERITY from the base image GPT.
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&base)
        .expect("open");
    let mut no_verity = default_parts();
    no_verity.remove(3);
    write_gpt(&mut f, &no_verity);
    drop(f);

    // Stick still has CKVERITY -> unexpected.
    let report = check_stick(&base, &stick, |_| {}).expect("check");
    assert!(!report.is_ok());
    assert_eq!(report.verity, Some(PartitionCheck::Unexpected));

    // Strip CKVERITY from stick too -> passes.
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&stick)
        .expect("open");
    write_gpt(&mut f, &no_verity);
    drop(f);
    let report = check_stick(&base, &stick, |_| {}).expect("check");
    assert!(report.is_ok(), "{report:?}");
    assert_eq!(report.verity, None);
}

#[test]
fn truncated_stick_reports_unreadable() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");
    let stick = dir.path().join("stick.img");
    fs::copy(&base, &stick).expect("copy");

    // Truncate right in the middle of CKROOT.
    let f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&stick)
        .expect("open");
    f.set_len(ROOT_FIRST * SECTOR_SIZE + 1024)
        .expect("truncate");
    drop(f);

    let (mut root_done, mut verity_start) = (0, None);
    let report = check_stick(&base, &stick, |p| match p.stage {
        CheckStage::Root => root_done = p.done,
        CheckStage::Verity => {
            verity_start.get_or_insert(p.done);
        }
        CheckStage::Efi => {}
    })
    .expect("check");
    assert!(!report.is_ok());
    assert!(matches!(report.root, PartitionCheck::Unreadable { .. }));
    // The verity bar starts at the bytes the root stage really compared, not at zero or the full root.
    assert_eq!(verity_start.unwrap_or(root_done), root_done);
}

#[test]
fn works_with_strict_sector_aligned_read_only_device() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");
    let stick = dir.path().join("stick.img");
    fs::copy(&base, &stick).expect("copy");

    // Make the stick file read-only at the OS level to verify we never open it for writing.
    let mut perms = fs::metadata(&stick).expect("meta").permissions();
    perms.set_readonly(true);
    fs::set_permissions(&stick, perms).expect("set readonly");

    let mut img_disk = AlignedDisk::new(StrictDevice(File::open(&base).expect("open base")));
    let mut stick_disk = AlignedDisk::new(StrictDevice(File::open(&stick).expect("open stick")));
    assert_eq!(
        stick_disk.write(b"x").expect_err("read only").kind(),
        std::io::ErrorKind::PermissionDenied
    );

    let report = check_stick(&base, &stick, |_| {}).expect("check path");
    assert!(report.is_ok(), "{report:?}");

    let report = check_stick_readers(&mut img_disk, &mut stick_disk, |_| {}).expect("check");
    assert!(report.is_ok(), "{report:?}");
    drop(stick_disk);

    // Restore writable permission so TempDir cleanup succeeds on Windows.
    let mut perms = fs::metadata(&stick).expect("meta").permissions();
    #[allow(clippy::permissions_set_readonly_false)]
    perms.set_readonly(false);
    fs::set_permissions(&stick, perms).expect("restore writable");
}

#[test]
fn reference_image_without_ckroot_is_rejected() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");
    let stick = dir.path().join("stick.img");
    fs::copy(&base, &stick).expect("copy");

    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&base)
        .expect("open");
    write_gpt(&mut f, &default_parts()[..2]);
    drop(f);

    let err = check_stick(&base, &stick, |_| {}).expect_err("should reject");
    assert!(err.to_string().contains("CKROOT"), "{err}");
}

#[test]
fn a_skipped_partition_does_not_count_as_checked_bytes() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");
    let stick = dir.path().join("stick.img");
    fs::copy(&base, &stick).expect("copy");
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&stick)
        .expect("open");
    write_gpt(&mut f, &default_parts()[..2]);
    drop(f);

    let mut last = 0;
    check_stick(&base, &stick, |p| last = p.done).expect("check");
    assert_eq!(last, 0, "nothing was compared");
}

#[test]
fn a_looping_directory_of_deleted_entries_is_reported_unreadable() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");
    let stick = dir.path().join("stick.img");
    fs::copy(&base, &stick).expect("copy");

    // Point the FAT32 root directory's only cluster at itself and fill it with deleted entries,
    // so the walk never meets a live entry or an end marker.
    let mut f = OpenOptions::new()
        .read(true)
        .write(true)
        .open(&stick)
        .expect("open");
    let efi = EFI_FIRST * SECTOR_SIZE;
    let mut bpb = [0_u8; 64];
    f.seek(SeekFrom::Start(efi)).expect("seek");
    std::io::Read::read_exact(&mut f, &mut bpb).expect("bpb");
    let sector = u64::from(u16::from_le_bytes([bpb[11], bpb[12]]));
    let per_cluster = u64::from(bpb[13]);
    let reserved = u64::from(u16::from_le_bytes([bpb[14], bpb[15]]));
    let fats = u64::from(bpb[16]);
    let fat_size = u64::from(u32::from_le_bytes([bpb[36], bpb[37], bpb[38], bpb[39]]));
    let root = u64::from(u32::from_le_bytes([bpb[44], bpb[45], bpb[46], bpb[47]]));
    for n in 0..fats {
        f.seek(SeekFrom::Start(
            efi + (reserved + n * fat_size) * sector + root * 4,
        ))
        .expect("seek");
        f.write_all(&u32::try_from(root).expect("cluster").to_le_bytes())
            .expect("fat");
    }
    let cluster = efi + (reserved + fats * fat_size + (root - 2) * per_cluster) * sector;
    let mut deleted = vec![0_u8; usize::try_from(per_cluster * sector).expect("size")];
    for entry in deleted.chunks_mut(32) {
        entry[0] = 0xE5;
    }
    f.seek(SeekFrom::Start(cluster)).expect("seek");
    f.write_all(&deleted).expect("dir");
    drop(f);

    let report = check_stick(&base, &stick, |_| {}).expect("check");
    assert!(
        matches!(report.efi, EfiCheck::Unreadable { .. }),
        "{:?}",
        report.efi
    );
}

#[test]
fn efi_names_differing_only_in_non_ascii_case_do_not_match() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");
    write_efi_file(&base, "EFI/\u{c9}.txt", b"a");
    let stick = dir.path().join("stick.img");
    fs::copy(&base, &stick).expect("copy");
    remove_efi_file(&stick, "EFI/\u{c9}.txt");
    write_efi_file(&stick, "EFI/\u{e9}.txt", b"a");

    let report = check_stick(&base, &stick, |_| {}).expect("check");
    assert!(
        matches!(report.efi, EfiCheck::Mismatch { .. }),
        "{:?}",
        report.efi
    );
}

#[test]
fn a_refused_verification_stops_the_check_and_runs_only_on_an_open_stick() {
    let dir = TempDir::new().expect("dir");
    let base = make_image(&dir, "base.img");
    let stick = dir.path().join("stick.img");
    fs::copy(&base, &stick).expect("copy");
    let refuse = |_: &File| Err(ck_admin_core::Error::Files("swapped".to_owned()));
    let err = check_stick_verified(&base, &stick, refuse, |_| {}).expect_err("refused");
    assert!(err.to_string().contains("swapped"), "{err}");

    let mut ran = false;
    let missing = dir.path().join("missing.img");
    check_stick_verified(
        &base,
        &missing,
        |_| {
            ran = true;
            Ok(())
        },
        |_| {},
    )
    .expect_err("no stick");
    assert!(!ran, "verify must not run when the stick cannot be opened");
    assert!(check_stick_verified(&base, &stick, |_| Ok(()), |_| {}).is_ok());
}
