//! Evidence a stick wrote but never sent to the Hub: the encrypted evidence logs and pictures on its
//! `CKSTATE` partition. Forge only copies these files; they are encrypted for the organisation and
//! Forge holds no key, so it never opens them.

// The stick writes these lowercase names itself; a name in other case is not its evidence.
#![allow(clippy::case_sensitive_file_extension_comparisons)]

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::time::Duration;

use ck_image::{find_config, read_partitions};
use ck_protocol::CONFIG_FILE;
use ext4_view::{Ext4, Ext4Error, Ext4Read, FileType};
use sha2::{Digest, Sha256};
use ureq::http::header::{AUTHORIZATION, CONTENT_TYPE};

use crate::Error;
use crate::hub::{HubSession, agent, checked_base, unreachable_hub};
use crate::image::{ImageConfiguration, parse_image_configuration};

/// The GPT name of the partition that survives a reboot (`tools/build-image` in ck-os).
const STATE_PARTITION: &str = "CKSTATE";
/// Where the stick writes evidence, inside that partition (`/var` lives in `/state/var`).
const EVIDENCE_DIR: &str = "/var/lib/ck/evidence";
/// The Hub refuses anything bigger (`MAX_LOG_BYTES`, `MAX_SNAPSHOT_BYTES`); say so here instead.
const MAX_LOG_BYTES: u64 = 16 * 1024 * 1024;
const MAX_PICTURE_BYTES: u64 = 8 * 1024 * 1024;
/// A stick that wrote more files than this is not read further.
const MAX_FILES: usize = 10_000;
/// All file bodies are held in memory before the first upload; a stick with more than this is read in
/// several runs (the uploaded files are then skipped by the Hub as the same content).
const MAX_TOTAL_BYTES: u64 = 256 * 1024 * 1024;

/// One file taken off the stick, named as the Hub keeps it (a picture loses its `.age`, as when the
/// stick uploads it itself, so a later upload by the stick finds the same file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceFile {
    pub name: String,
    pub sha256: String,
    pub bytes: Vec<u8>,
}

/// What was found on a stick.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct StickEvidence {
    pub files: Vec<EvidenceFile>,
    /// Files that were left out, with the reason.
    pub skipped: Vec<(String, String)>,
}

fn problem(text: impl Into<String>) -> Error {
    Error::Files(text.into())
}

/// The name the Hub keeps for a file of the evidence folder, or `None` for a file that is not
/// evidence (a `.sent` marker, a half-written file, anything else).
fn hub_name(name: &str) -> Option<(String, u64)> {
    if name.len() > 128
        || name.starts_with('.')
        || !name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return None;
    }
    if name.ends_with(".log") {
        return Some((name.to_owned(), MAX_LOG_BYTES));
    }
    let picture = name.strip_suffix(".age")?;
    // On the stick the kept copy is `<boot id>-<name>.age`; the stick uploads it as `<name>`, and so
    // does Forge, so a stick that comes online later finds the picture already there.
    let picture = strip_boot_id(picture);
    picture
        .ends_with(".jpg")
        .then(|| (picture.to_owned(), MAX_PICTURE_BYTES))
}

/// `name` without a leading `<boot id>-` (a UUID, as the kernel names a boot).
fn strip_boot_id(name: &str) -> &str {
    let bytes = name.as_bytes();
    let uuid = bytes.len() > 37
        && bytes[36] == b'-'
        && bytes[..36].iter().enumerate().all(|(i, b)| {
            if matches!(i, 8 | 13 | 18 | 23) {
                *b == b'-'
            } else {
                b.is_ascii_hexdigit()
            }
        });
    if uuid { &name[37..] } else { name }
}

/// Reads the evidence folder of the stick `disk` (a disk or an image file), as made by
/// [`AlignedDisk::new`].
///
/// # Errors
/// [`Error`] when the disk cannot be read or has no `CKSTATE` partition. A stick that has no
/// evidence folder yet is not an error: nothing was found.
pub fn read_stick_evidence<R: Read + Seek + Send + 'static>(
    mut disk: AlignedDisk<R>,
) -> Result<StickEvidence, Error> {
    let partitions = read_partitions(&mut disk)
        .map_err(|e| problem(format!("The stick's layout cannot be read: {e}")))?;
    let Some(state) = partitions.iter().find(|p| p.name == STATE_PARTITION) else {
        return Err(problem(
            "This disk has no CKSTATE partition: it is not a Keeper OS stick.",
        ));
    };
    let (start, len) = (state.start_byte(), state.end_byte() - state.start_byte());
    let reader = PartitionReader { disk, start, len };
    let fs = Ext4::load(Box::new(reader))
        .map_err(|e| problem(format!("The CKSTATE partition cannot be read: {e}")))?;
    let entries = match fs.read_dir(EVIDENCE_DIR) {
        Ok(entries) => entries,
        Err(Ext4Error::NotFound) => return Ok(StickEvidence::default()),
        Err(e) => return Err(problem(format!("The evidence folder cannot be read: {e}"))),
    };
    let mut found = StickEvidence::default();
    let mut entries = entries;
    let mut total = 0_u64;
    for entry in entries.by_ref().take(MAX_FILES) {
        let entry =
            entry.map_err(|e| problem(format!("The evidence folder cannot be read: {e}")))?;
        let Ok(name) = entry.file_name().as_str().map(str::to_owned) else {
            continue;
        };
        let Some((hub_name, limit)) = hub_name(&name) else {
            continue;
        };
        // Only plain files: a link could lead out of the evidence folder.
        let regular = entry.file_type().is_ok_and(|t| t == FileType::Regular);
        let size = entry.metadata().map_or(0, |m| m.len());
        if !regular || size == 0 {
            found
                .skipped
                .push((name, "not a regular, non-empty file".to_owned()));
            continue;
        }
        if size > limit {
            found.skipped.push((name, "too big for the Hub".to_owned()));
            continue;
        }
        if total + size > MAX_TOTAL_BYTES {
            found
                .skipped
                .push((name, "over the memory limit of one run".to_owned()));
            continue;
        }
        total += size;
        let mut bytes = Vec::new();
        fs.open(&entry.path())
            .map_err(|e| problem(format!("{name} cannot be read: {e}")))?
            .take(limit + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| Error::io(format!("reading {name}"), e))?;
        found.files.push(EvidenceFile {
            sha256: hex::encode(Sha256::digest(&bytes)),
            name: hub_name,
            bytes,
        });
    }
    if entries.next().is_some() {
        found.skipped.push((
            EVIDENCE_DIR.to_owned(),
            format!("more than {MAX_FILES} entries: the rest were not read"),
        ));
    }
    // Logs first, so the Hub has them even if a picture is refused.
    found.files.sort_by(|a, b| {
        (!a.name.ends_with(".log"), &a.name).cmp(&(!b.name.ends_with(".log"), &b.name))
    });
    Ok(found)
}

struct PartitionReader<R> {
    disk: AlignedDisk<R>,
    start: u64,
    len: u64,
}

impl<R: Read + Seek + Send> Ext4Read for PartitionReader<R> {
    fn read(
        &mut self,
        offset: u64,
        dst: &mut [u8],
    ) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
        // Fails closed: a filesystem offset past CKSTATE would read the next partition's bytes.
        if offset > self.len || dst.len() as u64 > self.len - offset {
            return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
        }
        self.disk.seek(SeekFrom::Start(self.start + offset))?;
        Ok(self.disk.read_exact(dst)?)
    }
}

/// Bytes read from the disk at once, and the alignment of every read. A raw disk (`\\.\PhysicalDriveN`,
/// `/dev/rdisk4`) only takes reads that start and end on a sector boundary, and the readers above ask
/// for any range; this is a multiple of 512 and 4096.
const READ_BLOCK: usize = 256 * 1024;

/// A read-only view of a disk that reads whole aligned blocks, so a raw disk can be read like a file.
/// It never asks the disk for its size (a raw disk reports none) and only seeks from the start.
pub struct AlignedDisk<R> {
    inner: R,
    position: u64,
    block: Vec<u8>,
    block_start: Option<u64>,
}

impl<R: Read + Seek> AlignedDisk<R> {
    #[must_use]
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            position: 0,
            block: Vec::new(),
            block_start: None,
        }
    }

    fn load(&mut self, start: u64) -> io::Result<()> {
        // The buffer is overwritten below; a failed read must not leave it labelled as the old block.
        self.block_start = None;
        self.inner.seek(SeekFrom::Start(start))?;
        self.block.resize(READ_BLOCK, 0);
        let mut filled = 0;
        while filled < READ_BLOCK {
            match self.inner.read(&mut self.block[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        self.block.truncate(filled);
        self.block_start = Some(start);
        Ok(())
    }
}

impl<R: Read + Seek> Read for AlignedDisk<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let start = self.position - self.position % READ_BLOCK as u64;
        if self.block_start != Some(start) {
            self.load(start)?;
        }
        let from = usize::try_from(self.position - start).unwrap_or(usize::MAX);
        let Some(rest) = self.block.get(from..) else {
            return Ok(0);
        };
        let n = rest.len().min(out.len());
        out[..n].copy_from_slice(&rest[..n]);
        self.position += n as u64;
        Ok(n)
    }
}

impl<R: Read + Seek> Seek for AlignedDisk<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(d) => self.position.checked_add_signed(d),
            // The end of a raw disk is not known.
            SeekFrom::End(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "the end of the disk is not known",
                ));
            }
        };
        self.position = position
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        Ok(self.position)
    }
}

/// Nothing is ever written to a stick here; the filesystem reader above asks for the trait only.
impl<R> Write for AlignedDisk<R> {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the stick is read only",
        ))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What reached the Hub from one stick.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Recovery {
    pub stick_id: String,
    /// Files the Hub now holds (also those it already held, with the same content).
    pub uploaded: Vec<String>,
    /// Files that were not sent, with the reason.
    pub skipped: Vec<(String, String)>,
    /// Why the upload stopped early (the Hub or the link failed); `uploaded` is still what went up.
    pub failed: Option<String>,
}

/// Reads the evidence of the stick at `disk` (a disk or an image file) and uploads it to the Hub for
/// the stick's own id, as the signed-in admin.
///
/// # Errors
/// [`Error`] when the disk cannot be read, the Hub cannot be reached or the session is not valid. A
/// file the Hub refuses is reported in [`Recovery::skipped`] and the others still go up.
pub fn recover_stick_evidence(
    hub: &str,
    session: &HubSession,
    disk: &Path,
) -> Result<Recovery, Error> {
    let file = File::open(disk).map_err(|e| Error::io(format!("opening {}", disk.display()), e))?;
    let mut disk = AlignedDisk::new(file);
    let stick_id = read_stick_id(&mut disk)?;
    send_stick_evidence(hub, session, &stick_id, disk)
}

/// Like [`recover_stick_evidence`] for a disk that is already open and a stick id that is known.
///
/// # Errors
/// See [`recover_stick_evidence`].
pub fn send_stick_evidence<R: Read + Seek + Send + 'static>(
    hub: &str,
    session: &HubSession,
    stick_id: &str,
    disk: AlignedDisk<R>,
) -> Result<Recovery, Error> {
    let found = read_stick_evidence(disk)?;
    let mut recovery = Recovery {
        stick_id: stick_id.to_owned(),
        skipped: found.skipped,
        ..Recovery::default()
    };
    for evidence in found.files {
        match upload_evidence_file(hub, session, stick_id, &evidence) {
            Ok(Ok(())) => recovery.uploaded.push(evidence.name),
            Ok(Err(why)) => recovery.skipped.push((evidence.name, why)),
            // An ended session is the caller's to handle; any other failure keeps what already went up.
            Err(e @ Error::SignedOut(_)) => return Err(e),
            Err(e) if recovery.uploaded.is_empty() => return Err(e),
            Err(e) => {
                recovery.failed = Some(e.to_string());
                break;
            }
        }
    }
    Ok(recovery)
}

/// The id of the stick, from the settings on its `CKCONFIG` partition.
///
/// # Errors
/// [`Error`] when the disk has no settings, or they cannot be read.
pub fn read_stick_id<R: Read + Seek>(disk: &mut AlignedDisk<R>) -> Result<String, Error> {
    let partitions = read_partitions(disk)
        .map_err(|e| problem(format!("The stick's layout cannot be read: {e}")))?;
    let config = find_config(&partitions).ok_or(Error::ImageNotConfigured)?;
    let slice = Slice::new(
        disk,
        config.start_byte(),
        config.end_byte() - config.start_byte(),
    );
    let fat = fatfs::FileSystem::new(slice, fatfs::FsOptions::new())
        .map_err(|e| problem(format!("The stick's settings cannot be read: {e}")))?;
    let mut bytes = Vec::new();
    fat.root_dir()
        .open_file(CONFIG_FILE)
        .map_err(|_| Error::ImageNotConfigured)?
        .take(MAX_SETTINGS_BYTES)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::io("reading the stick's settings", e))?;
    Ok(match parse_image_configuration(&bytes)? {
        ImageConfiguration::Registered(config) => config.stick_id,
        ImageConfiguration::Enrolment(config) => config.stick_id,
    }
    .to_string())
}

const MAX_SETTINGS_BYTES: u64 = 1024 * 1024;

/// One partition of the disk, read only, knowing its own end.
pub(crate) struct Slice<'a, R> {
    disk: &'a mut AlignedDisk<R>,
    start: u64,
    len: u64,
    position: u64,
    /// Bytes that may still be read; `u64::MAX` for no limit.
    budget: u64,
}

impl<'a, R> Slice<'a, R> {
    pub(crate) fn new(disk: &'a mut AlignedDisk<R>, start: u64, len: u64) -> Self {
        Self {
            disk,
            start,
            len,
            position: 0,
            budget: u64::MAX,
        }
    }

    /// Fails reads once `bytes` have been read in total. A crafted FAT whose directory chain loops
    /// would otherwise be read forever.
    pub(crate) fn with_read_budget(mut self, bytes: u64) -> Self {
        self.budget = bytes;
        self
    }
}

impl<R: Read + Seek> Read for Slice<'_, R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.budget == 0 {
            return Err(io::Error::other("read more than the partition can hold"));
        }
        let room = usize::try_from(self.len.saturating_sub(self.position)).unwrap_or(usize::MAX);
        let want = out.len().min(room);
        self.disk
            .seek(SeekFrom::Start(self.start + self.position))?;
        let n = self.disk.read(&mut out[..want])?;
        self.position += n as u64;
        self.budget = self.budget.saturating_sub(n as u64);
        Ok(n)
    }
}

impl<R: Read + Seek> Seek for Slice<'_, R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let position = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::Current(d) => self.position.checked_add_signed(d),
            SeekFrom::End(d) => self.len.checked_add_signed(d),
        };
        self.position = position
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before the start"))?;
        Ok(self.position)
    }
}

impl<R> Write for Slice<'_, R> {
    fn write(&mut self, _: &[u8]) -> io::Result<usize> {
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "the stick is read only",
        ))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// `Ok(Err(why))` is a file the Hub refused; the rest of the files may still go.
fn upload_evidence_file(
    hub: &str,
    session: &HubSession,
    stick_id: &str,
    file: &EvidenceFile,
) -> Result<Result<(), String>, Error> {
    let base = checked_base(hub)?;
    let url = session.org_url(base, &format!("/sticks/{stick_id}/evidence/{}", file.name))?;
    let answer = agent()
        .put(url)
        .config()
        // A log may be 16 MiB over a slow link.
        .timeout_global(Some(Duration::from_secs(300)))
        .build()
        .header(AUTHORIZATION, session.authorization()?)
        .header(CONTENT_TYPE, "application/octet-stream")
        .header("x-ck-file-sha256", &file.sha256)
        .send(file.bytes.as_slice())
        .map_err(|e| unreachable_hub(base, &e))?;
    match answer.status().as_u16() {
        200 => Ok(Ok(())),
        401 => Err(Error::SignedOut(
            "Please sign in again to upload the evidence.".into(),
        )),
        403 => Err(Error::Hub(
            "Only an organisation admin may upload evidence.".into(),
        )),
        404 => Err(Error::NoSuchStick),
        400 | 409 | 413 => Ok(Err(format!(
            "the Hub refused it ({})",
            answer.status().as_u16()
        ))),
        status => Err(Error::Hub(format!(
            "The Hub responded with {status} while uploading the evidence."
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// Fails every read at or past `fail_from`, after delivering a few bytes of it.
    struct Flaky(Cursor<Vec<u8>>, u64);
    impl Read for Flaky {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if self.0.position() >= self.1 {
                return Err(io::Error::other("boom"));
            }
            let n = out.len().min(16);
            self.0.read(&mut out[..n])
        }
    }
    impl Seek for Flaky {
        fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
            self.0.seek(to)
        }
    }

    #[test]
    fn a_failed_block_load_is_not_served_as_the_old_block() {
        let data: Vec<u8> = (0..READ_BLOCK * 2)
            .map(|i| u8::try_from(i % 251).unwrap())
            .collect();
        let mut disk = AlignedDisk::new(Flaky(Cursor::new(data.clone()), READ_BLOCK as u64 + 16));
        let mut first = [0; 8];
        disk.read_exact(&mut first).unwrap();
        disk.seek(SeekFrom::Start(READ_BLOCK as u64)).unwrap();
        assert!(disk.read(&mut first).is_err());
        disk.seek(SeekFrom::Start(0)).unwrap();
        let mut again = [0; 8];
        disk.read_exact(&mut again).unwrap();
        assert_eq!(again, data[..8]);
    }
}
