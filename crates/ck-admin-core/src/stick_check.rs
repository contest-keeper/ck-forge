//! Compares a stick's read-only system parts against the original OS image.
//!
//! Only the partitions that must never change are checked: the EFI system partition (compared by
//! file paths and contents, because the OS mounts it writable and may change FAT metadata such as
//! the dirty bit or timestamps), `CKROOT`, and `CKVERITY` (when present in the reference image).
//! `CKCONFIG`, `CKSTATE`, the GPT headers/entries, and trailing unpartitioned space are skipped.
//!
//! Both the reference image and the stick are opened strictly read-only and read through
//! [`AlignedDisk`], so raw disk devices work without mounting, unmounting, or writing anything.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use ck_image::{Guid, Partition, read_partitions};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::Error;
use crate::stick_evidence::{AlignedDisk, Slice};

/// The GPT name of the read-only root partition (`tools/build-image` in ck-os).
const ROOT_PARTITION: &str = "CKROOT";
/// The GPT name of the dm-verity hash-tree partition (`tools/build-image` in ck-os).
const VERITY_PARTITION: &str = "CKVERITY";
/// Streaming chunk size for raw partition reads (matches `AlignedDisk`'s 256 KiB read block).
const RAW_CHUNK: usize = 256 * 1024;
/// Streaming chunk size for hashing files inside the EFI FAT filesystem.
const EFI_CHUNK: usize = 64 * 1024;
/// Maximum directory depth walked on the EFI partition.
/// Guards against infinite recursion on a cyclic or crafted FAT directory table.
const MAX_EFI_DEPTH: usize = 32;
/// Maximum number of files walked on the EFI partition.
/// Guards against unbounded memory use on a crafted FAT filesystem with millions of entries.
const MAX_EFI_FILES: usize = 10_000;
/// Extra bytes allowed beyond twice the EFI partition while walking it (FAT table and directory re-reads).
const EFI_READ_SLACK: u64 = 1024 * 1024;
/// Top-level folder Windows creates when it touches a FAT volume.
const WINDOWS_METADATA_PREFIX: &str = "system volume information/";

/// Which part of the stick is currently being checked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckStage {
    Efi,
    Root,
    Verity,
}

impl CheckStage {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Efi => "EFI",
            Self::Root => ROOT_PARTITION,
            Self::Verity => VERITY_PARTITION,
        }
    }
}

/// Progress reported while checking a stick against a reference image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckProgress {
    pub stage: CheckStage,
    /// Bytes checked so far across the raw partitions (0 while scanning EFI files).
    pub done: u64,
    /// Total bytes across the raw partitions to compare (`CKROOT` plus optional `CKVERITY`).
    pub total: u64,
}

/// Outcome of comparing the files on the EFI system partition.
///
/// Raw partition bytes are not compared because the OS mounts EFI writable and may change FAT
/// metadata (such as the dirty bit, timestamps, or `FSInfo` counters) during a normal boot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum EfiCheck {
    /// Every non-ignored file matches in path (case-insensitively, as FAT is) and content.
    Ok {
        files: usize,
        /// Extra files under `System Volume Information/` that Windows may create when mounting
        /// the volume. Ignored for pass/fail, but listed so the admin can review them.
        ignored: Vec<String>,
    },
    /// One or more files were added, removed, or modified.
    Mismatch {
        added: Vec<String>,
        missing: Vec<String>,
        modified: Vec<String>,
        ignored: Vec<String>,
    },
    /// The stick has no EFI system partition.
    Missing,
    /// The stick has more than one EFI system partition.
    Duplicate { count: usize },
    /// The stick's EFI partition could not be opened or walked as a FAT filesystem.
    Unreadable { reason: String },
}

/// Outcome of comparing a raw read-only partition (`CKROOT` or `CKVERITY`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum PartitionCheck {
    /// Exact byte-for-byte match over the partition's length.
    Ok { bytes: u64, sha256: String },
    /// Same size, but at least one byte differs.
    Mismatch {
        bytes: u64,
        first_diff: u64,
        expected_sha256: String,
        actual_sha256: String,
    },
    /// The stick's partition is a different size from the reference image's partition.
    SizeMismatch { expected: u64, actual: u64 },
    /// The partition is missing on the stick.
    Missing,
    /// The stick has more than one partition with this name.
    Duplicate { count: usize },
    /// The stick contains this partition even though the reference image does not.
    Unexpected,
    /// Reading the partition failed (for example, the stick ended before the partition did).
    Unreadable { reason: String },
}

/// Result of comparing a stick's immutable system parts against a reference OS image.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StickCheck {
    pub efi: EfiCheck,
    pub root: PartitionCheck,
    /// Present when the reference image has a `CKVERITY` partition, or when the stick
    /// unexpectedly contains one.
    pub verity: Option<PartitionCheck>,
}

impl StickCheck {
    /// Whether all checked parts match the reference image.
    #[must_use]
    pub fn is_ok(&self) -> bool {
        let efi_ok = matches!(self.efi, EfiCheck::Ok { .. });
        let root_ok = matches!(self.root, PartitionCheck::Ok { .. });
        let verity_ok = self
            .verity
            .as_ref()
            .is_none_or(|verity| matches!(verity, PartitionCheck::Ok { .. }));
        efi_ok && root_ok && verity_ok
    }
}

struct EfiFile {
    display: String,
    size: u64,
    sha256: [u8; 32],
}

fn problem(text: impl Into<String>) -> Error {
    Error::Files(text.into())
}

fn partition_len(part: &Partition) -> Result<u64, Error> {
    part.end_byte()
        .checked_sub(part.start_byte())
        .ok_or_else(|| problem("A partition has invalid start and end sectors."))
}

fn find_unique(
    partitions: &[Partition],
    predicate: impl Fn(&Partition) -> bool,
) -> Result<Option<&Partition>, usize> {
    let mut matches = partitions.iter().filter(|p| predicate(p));
    let Some(first) = matches.next() else {
        return Ok(None);
    };
    let extra = matches.count();
    if extra > 0 {
        // Guards against a decoy partition with the same type or name hiding a tampered copy.
        Err(extra + 1)
    } else {
        Ok(Some(first))
    }
}

/// Compares the stick at `stick` (a raw disk path or an image file) against the reference OS image
/// at `image`.
///
/// Both paths are opened strictly read-only with [`File::open`]; the stick is never mounted,
/// unmounted, or modified.
pub fn check_stick(
    image: &Path,
    stick: &Path,
    progress: impl FnMut(CheckProgress),
) -> Result<StickCheck, Error> {
    check_stick_verified(image, stick, |_| Ok(()), progress)
}

/// Like [`check_stick`], and runs `verify` once the stick is open and before anything is read. The
/// open stick is handed to `verify` and held while it runs, so a disk that is the one listed at that moment and was
/// opened before it cannot have been replaced in between; a refusal from `verify` stops the check.
pub fn check_stick_verified(
    image: &Path,
    stick: &Path,
    verify: impl FnOnce(&File) -> Result<(), Error>,
    progress: impl FnMut(CheckProgress),
) -> Result<StickCheck, Error> {
    let image_file =
        File::open(image).map_err(|e| Error::io(format!("opening {}", image.display()), e))?;
    let stick_file =
        File::open(stick).map_err(|e| Error::io(format!("opening {}", stick.display()), e))?;
    verify(&stick_file)?;
    let mut image_disk = AlignedDisk::new(image_file);
    let mut stick_disk = AlignedDisk::new(stick_file);
    check_stick_readers(&mut image_disk, &mut stick_disk, progress)
}

/// Like [`check_stick`], over already-opened [`AlignedDisk`] readers.
pub fn check_stick_readers<I: Read + Seek, S: Read + Seek>(
    image: &mut AlignedDisk<I>,
    stick: &mut AlignedDisk<S>,
    mut progress: impl FnMut(CheckProgress),
) -> Result<StickCheck, Error> {
    let image_parts = read_partitions(image)
        .map_err(|e| problem(format!("The reference image's layout cannot be read: {e}")))?;
    let stick_parts = read_partitions(stick)
        .map_err(|e| problem(format!("The stick's layout cannot be read: {e}")))?;

    let image_efi = match find_unique(&image_parts, |p| p.type_guid == Guid::EFI_SYSTEM) {
        Ok(Some(part)) => part,
        Ok(None) => return Err(problem("The reference image has no EFI system partition.")),
        Err(count) => {
            return Err(problem(format!(
                "The reference image has {count} EFI system partitions; expected one."
            )));
        }
    };
    let image_root = match find_unique(&image_parts, |p| p.name == ROOT_PARTITION) {
        Ok(Some(part)) => part,
        Ok(None) => {
            return Err(problem(
                "The reference image has no CKROOT partition to compare against.",
            ));
        }
        Err(count) => {
            return Err(problem(format!(
                "The reference image has {count} CKROOT partitions; expected one."
            )));
        }
    };
    let image_verity = match find_unique(&image_parts, |p| p.name == VERITY_PARTITION) {
        Ok(part) => part,
        Err(count) => {
            return Err(problem(format!(
                "The reference image has {count} CKVERITY partitions; expected one."
            )));
        }
    };

    let root_len = partition_len(image_root)?;
    let verity_len = match image_verity {
        Some(part) => Some(partition_len(part)?),
        None => None,
    };
    let total = root_len.saturating_add(verity_len.unwrap_or(0));

    progress(CheckProgress {
        stage: CheckStage::Efi,
        done: 0,
        total,
    });
    let efi = check_efi(image, image_efi, stick, &stick_parts)?;

    // The bytes really compared in the root stage (also when a read fails midway) carry into the verity bar.
    let root_done = std::cell::Cell::new(0_u64);
    let mut progress = |p: CheckProgress| {
        if p.stage == CheckStage::Root {
            root_done.set(p.done);
        }
        progress(p);
    };

    let root = check_partition(
        CheckStage::Root,
        ROOT_PARTITION,
        image,
        image_root,
        stick,
        &stick_parts,
        0,
        total,
        &mut progress,
    )?;

    let verity = match image_verity {
        Some(part) => Some(check_partition(
            CheckStage::Verity,
            VERITY_PARTITION,
            image,
            part,
            stick,
            &stick_parts,
            root_done.get(),
            total,
            &mut progress,
        )?),
        None => match find_unique(&stick_parts, |p| p.name == VERITY_PARTITION) {
            Ok(None) => None,
            // Guards against an unexpected verity partition on a stick whose image had none.
            Ok(Some(_)) => Some(PartitionCheck::Unexpected),
            Err(count) => Some(PartitionCheck::Duplicate { count }),
        },
    };

    Ok(StickCheck { efi, root, verity })
}

fn check_efi<I: Read + Seek, S: Read + Seek>(
    image: &mut AlignedDisk<I>,
    image_efi: &Partition,
    stick: &mut AlignedDisk<S>,
    stick_parts: &[Partition],
) -> Result<EfiCheck, Error> {
    let expected = read_efi_files(image, image_efi).map_err(|reason| {
        problem(format!(
            "The reference image's EFI partition cannot be read: {reason}"
        ))
    })?;
    let stick_efi = match find_unique(stick_parts, |p| p.type_guid == Guid::EFI_SYSTEM) {
        Ok(Some(part)) => part,
        Ok(None) => return Ok(EfiCheck::Missing),
        Err(count) => return Ok(EfiCheck::Duplicate { count }),
    };
    let actual = match read_efi_files(stick, stick_efi) {
        Ok(files) => files,
        Err(reason) => return Ok(EfiCheck::Unreadable { reason }),
    };

    let mut added = Vec::new();
    let mut missing = Vec::new();
    let mut modified = Vec::new();
    let mut ignored = Vec::new();

    for (key, expected_file) in &expected {
        match actual.get(key) {
            None => missing.push(expected_file.display.clone()),
            Some(actual_file)
                if actual_file.size != expected_file.size
                    || actual_file.sha256 != expected_file.sha256 =>
            {
                modified.push(expected_file.display.clone());
            }
            Some(_) => {}
        }
    }
    for (key, actual_file) in &actual {
        if expected.contains_key(key) {
            continue;
        }
        if key.starts_with(WINDOWS_METADATA_PREFIX) {
            ignored.push(actual_file.display.clone());
        } else {
            added.push(actual_file.display.clone());
        }
    }

    if added.is_empty() && missing.is_empty() && modified.is_empty() {
        Ok(EfiCheck::Ok {
            files: expected.len(),
            ignored,
        })
    } else {
        Ok(EfiCheck::Mismatch {
            added,
            missing,
            modified,
            ignored,
        })
    }
}

fn read_efi_files<R: Read + Seek>(
    disk: &mut AlignedDisk<R>,
    part: &Partition,
) -> Result<BTreeMap<String, EfiFile>, String> {
    let Some(len) = part.end_byte().checked_sub(part.start_byte()) else {
        return Err("invalid partition bounds".to_owned());
    };
    // A sound walk reads each cluster about once; twice the partition plus slack ends a looping chain.
    let slice = Slice::new(disk, part.start_byte(), len)
        .with_read_budget(len.saturating_mul(2).saturating_add(EFI_READ_SLACK));
    // `FsOptions::new()` does not update access dates; do not call `unmount()` so no flush write
    // is ever attempted. `Slice::write` also fails closed with PermissionDenied.
    let fs = fatfs::FileSystem::new(slice, fatfs::FsOptions::new())
        .map_err(|e| format!("not a readable FAT volume: {e}"))?;
    let mut files = BTreeMap::new();
    let mut buf = vec![0_u8; EFI_CHUNK];
    walk_dir(&fs.root_dir(), "", 0, &mut files, &mut buf)?;
    Ok(files)
}

fn walk_dir<IO: fatfs::ReadWriteSeek>(
    dir: &fatfs::Dir<'_, IO>,
    prefix: &str,
    depth: usize,
    files: &mut BTreeMap<String, EfiFile>,
    buf: &mut [u8],
) -> Result<(), String> {
    if depth > MAX_EFI_DEPTH {
        return Err(format!("directory nesting exceeds {MAX_EFI_DEPTH} levels"));
    }
    for entry in dir.iter() {
        let entry = entry.map_err(|e| format!("reading directory entry: {e}"))?;
        let name = entry.file_name();
        if name == "." || name == ".." {
            continue;
        }
        let path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if entry.is_dir() {
            walk_dir(&entry.to_dir(), &path, depth + 1, files, buf)?;
            continue;
        }
        if !entry.is_file() {
            continue;
        }
        if files.len() >= MAX_EFI_FILES {
            return Err(format!("more than {MAX_EFI_FILES} files on EFI partition"));
        }
        let mut reader = entry.to_file();
        let mut hasher = Sha256::new();
        let mut size = 0_u64;
        loop {
            match reader.read(buf) {
                Ok(0) => break,
                Ok(n) => {
                    hasher.update(&buf[..n]);
                    size = size.saturating_add(n as u64);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(format!("reading {path}: {e}")),
            }
        }
        // Guards against a FAT cluster chain that ends before the size the entry declares: fatfs reads
        // such a file as shorter without an error, so it could match a reference file cut the same way.
        if size != entry.len() {
            return Err(format!("{path} ends before its declared size"));
        }
        // FAT compares names case-insensitively through a Unicode table we do not have, so only ASCII is
        // folded; a name that differs from the reference in non-ASCII case reads as added plus missing,
        // which fails closed. EFI paths are ASCII.
        let key = path.to_ascii_lowercase();
        let record = EfiFile {
            display: path,
            size,
            sha256: hasher.finalize().into(),
        };
        // Guards against a crafted FAT directory holding two entries whose names collide in ASCII case.
        if files.insert(key, record).is_some() {
            return Err("duplicate file path on EFI partition".to_owned());
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn check_partition<I: Read + Seek, S: Read + Seek>(
    stage: CheckStage,
    name: &str,
    image: &mut AlignedDisk<I>,
    image_part: &Partition,
    stick: &mut AlignedDisk<S>,
    stick_parts: &[Partition],
    base_done: u64,
    total: u64,
    progress: &mut impl FnMut(CheckProgress),
) -> Result<PartitionCheck, Error> {
    let expected = partition_len(image_part)?;
    let stick_part = match find_unique(stick_parts, |p| p.name == name) {
        Ok(Some(part)) => part,
        Ok(None) => {
            progress(CheckProgress {
                stage,
                done: base_done,
                total,
            });
            return Ok(PartitionCheck::Missing);
        }
        Err(count) => {
            progress(CheckProgress {
                stage,
                done: base_done,
                total,
            });
            return Ok(PartitionCheck::Duplicate { count });
        }
    };
    let actual = partition_len(stick_part)?;
    if actual != expected {
        progress(CheckProgress {
            stage,
            done: base_done,
            total,
        });
        return Ok(PartitionCheck::SizeMismatch { expected, actual });
    }

    image
        .seek(SeekFrom::Start(image_part.start_byte()))
        .map_err(|e| Error::io(format!("seeking to {name} in reference image"), e))?;
    if let Err(e) = stick.seek(SeekFrom::Start(stick_part.start_byte())) {
        return Ok(PartitionCheck::Unreadable {
            reason: e.to_string(),
        });
    }

    let mut img_buf = vec![0_u8; RAW_CHUNK];
    let mut stick_buf = vec![0_u8; RAW_CHUNK];
    let mut img_hasher = Sha256::new();
    let mut stick_hasher = Sha256::new();
    let mut first_diff = None;
    let mut done = 0_u64;

    progress(CheckProgress {
        stage,
        done: base_done,
        total,
    });

    while done < expected {
        let want = usize::try_from(expected - done)
            .unwrap_or(RAW_CHUNK)
            .min(RAW_CHUNK);
        let img_slice = &mut img_buf[..want];
        let stick_slice = &mut stick_buf[..want];

        image
            .read_exact(img_slice)
            .map_err(|e| Error::io(format!("reading {name} from reference image"), e))?;
        if let Err(e) = stick.read_exact(stick_slice) {
            return Ok(PartitionCheck::Unreadable {
                reason: e.to_string(),
            });
        }

        img_hasher.update(&*img_slice);
        stick_hasher.update(&*stick_slice);

        if first_diff.is_none()
            && let Some(offset) = img_slice
                .iter()
                .zip(stick_slice.iter())
                .position(|(a, b)| a != b)
        {
            first_diff = Some(done + offset as u64);
        }

        done += want as u64;
        progress(CheckProgress {
            stage,
            done: base_done.saturating_add(done),
            total,
        });
    }

    let expected_sha256 = hex::encode(img_hasher.finalize());
    let actual_sha256 = hex::encode(stick_hasher.finalize());
    match first_diff {
        None => Ok(PartitionCheck::Ok {
            bytes: expected,
            sha256: expected_sha256,
        }),
        Some(first_diff) => Ok(PartitionCheck::Mismatch {
            bytes: expected,
            first_diff,
            expected_sha256,
            actual_sha256,
        }),
    }
}
