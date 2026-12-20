use std::borrow::Cow;
use std::fs::{File, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::thread::{self, ScopedJoinHandle};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::Error;
use crate::backend::DiskBackend;
use crate::thin::{self, Parts};

/// Disks only take whole sectors, so the last block is padded with zeros to this size.
const SECTOR: usize = 512;
/// Large blocks keep a slow stick busy. Not larger: reading a hard disk in 16 MiB blocks measured
/// 112 MB/s where 1, 2 and 4 MiB all gave 163 MB/s. A whole number of sectors.
const BLOCK: usize = 4 * 1024 * 1024;
/// Blocks that may wait between the thread that reads and a thread that writes.
const IN_FLIGHT: usize = 3;
/// The first bytes of a stick hold its partition tables. Windows reads them as soon as they are on a
/// stick it cannot take offline, and resets the stick while it does, which fails the write with "The
/// device is not ready". So they are written as zeros at first and for real only at the very end.
const START: u64 = 1024 * 1024;
/// How often the start is read back while Windows resets the stick after it was written.
const START_READS: u32 = 20;

/// What came of writing one stick.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Written {
    /// SHA-256 of the image, which the stick was read back and checked against.
    pub sha256: String,
    /// Bytes of the image that the stick already held, so they were not written again.
    pub unchanged: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Phase {
    Writing,
    Verifying,
}

/// The path that opens disk `number` as a raw device: `\\.\PhysicalDriveN` on Windows.
#[must_use]
pub fn disk_path(number: u32) -> PathBuf {
    crate::backend::system().raw_path(number)
}

/// Copies `image` to `target`, then reads `target` back and compares. Returns the image's SHA-256
/// as hex. `progress` gets the phase, the bytes done and the total.
///
/// `target` is a file, which is created if it does not exist; a device is refused, because disks
/// go through [`write_disk_images`]. The last block is padded to a whole sector. `image` can be a
/// thin image, see [`crate::thin`].
pub fn write_image(
    image: &Path,
    target: &Path,
    mut progress: impl FnMut(Phase, u64, u64),
) -> Result<String, Error> {
    let mut results =
        write_image_to_all(image, &[target.to_path_buf()], |_, phase, done, total| {
            progress(phase, done, total);
        })?;
    results.remove(0).map(|written| written.sha256)
}

/// Like [`write_image`], and stops with [`Error::Cancelled`] when `cancelled` says so.
pub fn write_image_cancellable(
    image: &Path,
    target: &Path,
    cancelled: Cancelled<'_>,
    mut progress: impl FnMut(Phase, u64, u64),
) -> Result<String, Error> {
    let jobs = [(image.to_path_buf(), target.to_path_buf())];
    let mut results = write_targets(&jobs, None, cancelled, |_, phase, done, total| {
        progress(phase, done, total);
    })?;
    results.remove(0).map(|written| written.sha256)
}

/// Writes `image` to every target at once. See [`write_images`]; this is the same image for all.
pub fn write_image_to_all(
    image: &Path,
    targets: &[PathBuf],
    progress: impl FnMut(usize, Phase, u64, u64),
) -> Result<Vec<Result<Written, Error>>, Error> {
    let jobs: Vec<(PathBuf, PathBuf)> = targets
        .iter()
        .map(|target| (image.to_path_buf(), target.clone()))
        .collect();
    write_images(&jobs, progress)
}

/// Writes every image of `jobs` (an image and its target) at once, then reads every target back
/// and compares.
///
/// The images must be the same size and made of the same base; what they share is read once. Each
/// target has its own writer thread, and a checker reads back what was flushed a distance ago, so
/// the check sees the device and not the cache. A target that already holds a similar image is
/// written only where it differs; the final check still reads all of it.
///
/// Returns one result per job, in order: the image's SHA-256 as hex, or what went wrong with that
/// target. One failing target does not stop the others; an image that cannot be opened, or images
/// that do not belong together, fail the whole call before anything is written. `progress` gets
/// the job index, the phase, the bytes done and the total, always on the calling thread.
pub fn write_images(
    jobs: &[(PathBuf, PathBuf)],
    progress: impl FnMut(usize, Phase, u64, u64),
) -> Result<Vec<Result<Written, Error>>, Error> {
    write_targets(jobs, None, NEVER, progress)
}

/// Asked between blocks whether the write should stop.
pub type Cancelled<'a> = &'a (dyn Fn() -> bool + Sync);

/// A write that nobody cancels.
const NEVER: Cancelled<'static> = &|| false;

/// Writes images to the physical disks already checked and prepared by the caller.
pub fn write_disk_images(
    jobs: &[(PathBuf, PathBuf)],
    disks: &[crate::Disk],
    progress: impl FnMut(usize, Phase, u64, u64),
) -> Result<Vec<Result<Written, Error>>, Error> {
    write_disk_images_cancellable(jobs, disks, NEVER, progress)
}

/// Like [`write_disk_images`], and stops with [`Error::Cancelled`] when `cancelled` says so. It is
/// asked before each block of the image is read, so a stop takes effect within a block or two. The
/// disks are then only partly written and must be written again.
pub fn write_disk_images_cancellable(
    jobs: &[(PathBuf, PathBuf)],
    disks: &[crate::Disk],
    cancelled: Cancelled<'_>,
    progress: impl FnMut(usize, Phase, u64, u64),
) -> Result<Vec<Result<Written, Error>>, Error> {
    write_disk_images_with(crate::backend::system(), jobs, disks, cancelled, progress)
}

pub(crate) fn write_disk_images_with(
    backend: &dyn DiskBackend,
    jobs: &[(PathBuf, PathBuf)],
    disks: &[crate::Disk],
    cancelled: Cancelled<'_>,
    progress: impl FnMut(usize, Phase, u64, u64),
) -> Result<Vec<Result<Written, Error>>, Error> {
    if jobs.len() != disks.len() {
        return Err(Error::io(
            "matching images with the prepared disks",
            io::ErrorKind::InvalidInput.into(),
        ));
    }
    write_targets(jobs, Some((backend, disks)), cancelled, progress)
}

fn write_targets(
    jobs: &[(PathBuf, PathBuf)],
    disks: Option<(&dyn DiskBackend, &[crate::Disk])>,
    cancelled: Cancelled<'_>,
    mut progress: impl FnMut(usize, Phase, u64, u64),
) -> Result<Vec<Result<Written, Error>>, Error> {
    let images: Vec<&Path> = jobs.iter().map(|(image, _)| image.as_path()).collect();
    let parts = open_together(&images)?;
    let Some(first) = parts.first() else {
        return Ok(Vec::new());
    };
    let (total, head_len) = (first.len(), first.head_len);
    let tail = first.tail.clone();

    let mut results: Vec<Option<Result<Written, Error>>> = jobs.iter().map(|_| None).collect();
    let mut writers = Vec::new();
    for (index, parts) in parts.into_iter().enumerate() {
        let (image, target) = (&jobs[index].0, &jobs[index].1);
        if let Some((backend, disks)) = disks {
            let disk = &disks[index];
            if *target != backend.raw_path(disk.number) {
                return Err(Error::Prepare {
                    number: disk.number,
                    detail: "The write path does not match the prepared disk.".to_owned(),
                });
            }
            disk.recheck_identity(backend)?;
        }
        // Windows opens physical drives with OPEN_EXISTING. Only file targets may be created.
        match OpenOptions::new()
            .read(true)
            .write(true)
            .create(disks.is_none())
            .truncate(false)
            .open(target)
        {
            Ok(mut out) => {
                // The opened handle, not the path: a link swapped in after the caller looked would
                // lead a file write onto a raw disk, past every disk check.
                if disks.is_none() && !out.metadata().is_ok_and(|meta| meta.is_file()) {
                    let context = format!("opening {} for writing", target.display());
                    let why = io::Error::other("This is not a regular file.");
                    results[index] = Some(Err(Error::io(context, why)));
                    continue;
                }
                let compare = holds_the_image(&mut out, &tail, head_len, total);
                // The probe moved the file; writing starts at its beginning.
                match out.rewind() {
                    Ok(()) => writers.push(Writer {
                        index,
                        out,
                        head: parts.head,
                        compare,
                        image,
                        target,
                        disk_len: disks.map(|(_, disks)| disks[index].size),
                    }),
                    Err(e) => {
                        let context = format!("opening {} for writing", target.display());
                        results[index] = Some(Err(Error::io(context, e)));
                    }
                }
            }
            Err(e) => {
                let context = format!("opening {} for writing", target.display());
                results[index] = Some(Err(Error::io(context, e)));
            }
        }
    }

    let shared = Shared {
        tail: &tail,
        head_len,
        total,
        cancelled,
    };
    let outcomes = write_all_targets(&shared, writers, cancelled, &mut progress)?;
    for (index, written, read_back) in outcomes {
        // A write that failed is the reason; the check then only ran out of data to read.
        results[index] = Some(match (written, read_back) {
            (Err(error), _) | (Ok(_), Err(error)) => Err(error),
            (Ok((written, check)), Ok(read_back)) if read_back == check => Ok(written),
            (Ok((_, check)), Ok(read_back)) => Err(Error::Mismatch {
                written: check,
                read_back,
            }),
        });
    }
    // A stop in the start of the images ends one writer at a time; it is still one stop.
    let results: Vec<_> = results.into_iter().flatten().collect();
    if results
        .iter()
        .any(|result| matches!(result, Err(Error::Cancelled)))
    {
        return Err(Error::Cancelled);
    }
    Ok(results)
}

/// Checks that `images` can be written together, and returns the size of each, without writing
/// anything. Run it before a disk is erased, so that a set of images that does not fit together
/// leaves the disks as they are. Fails for an image that cannot be opened, for thin images whose
/// base is not what they were made from, and for images of different bases or sizes.
pub fn check_images(images: &[PathBuf]) -> Result<u64, Error> {
    let images: Vec<&Path> = images.iter().map(PathBuf::as_path).collect();
    Ok(open_together(&images)?.first().map_or(0, Parts::len))
}

fn open_together(images: &[&Path]) -> Result<Vec<Parts>, Error> {
    let mut parts = Vec::new();
    for image in images {
        parts.push(thin::open(image)?);
    }
    if let Some(first) = parts.first() {
        if first.len() == 0 {
            return Err(Error::EmptyImage);
        }
        if parts.iter().any(|other| !first.shares_tail_with(other)) {
            return Err(Error::Thin(
                "The images were not created from the same base image, so they cannot be written together."
                    .to_owned(),
            ));
        }
    }
    Ok(parts)
}

/// What one target is written from and to.
struct Writer<'a> {
    index: usize,
    out: File,
    /// The start of this target's own image, if it has one.
    head: Option<File>,
    /// Whether the target already holds the image, so each block is compared with what is there
    /// and only written when it differs.
    compare: bool,
    image: &'a Path,
    target: &'a Path,
    /// The size of the disk, for a target that is one: its backup partition table goes at its end.
    disk_len: Option<u64>,
}

/// What every target is written from.
struct Shared<'a> {
    /// The file the rest of the images is read from, after the first `head_len` bytes.
    tail: &'a Path,
    head_len: u64,
    /// The size of an image: its own start and the rest.
    total: u64,
    /// Asked before each block of an image is read, the start of it included.
    cancelled: Cancelled<'a>,
}

/// For each target, in order of the jobs: how its write went with the digest the check must find,
/// and the digest of what was read back.
type Outcomes = Vec<(
    usize,
    Result<(Written, String), Error>,
    Result<String, Error>,
)>;

/// After this many bytes a writer flushes, and tells its checker how far the target is flushed.
const FLUSH_EVERY: u64 = if cfg!(test) {
    BLOCK as u64
} else {
    64 * 1024 * 1024
};
/// The checker stays this far behind the flushed part. Recently written data may still be in the
/// system's cache, which would check the cache and not the target.
const CHECK_LAG: u64 = if cfg!(test) {
    2 * BLOCK as u64
} else {
    256 * 1024 * 1024
};

/// What a checker reads: the target, but only as far as its writer has said it is flushed.
struct Trailing {
    file: File,
    position: u64,
    flushed: u64,
    marks: Receiver<u64>,
}

impl Read for Trailing {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let end = self.position + buffer.len() as u64;
        while self.flushed < end {
            match self.marks.recv() {
                Ok(mark) => self.flushed = self.flushed.max(mark),
                // The writer ended without flushing all, so it failed; its error is the one told.
                Err(_) => return Err(io::ErrorKind::BrokenPipe.into()),
            }
        }
        let read = self.file.read(buffer)?;
        self.position += read as u64;
        Ok(read)
    }
}

/// The write pass: one thread reads the shared rest of the image and hands every block to one
/// writer thread per target, which first writes its own start. A checker thread per target reads
/// back what its writer has flushed, while the writing goes on. Returns, per target, how the
/// writer fared (the SHA-256 of what it wrote) and what the checker read (its SHA-256).
///
/// `progress` gets the writing and the checking as they go, both of one target at the same time.
/// The writing reaches its end only after the final flush.
fn write_all_targets(
    shared: &Shared<'_>,
    writers: Vec<Writer<'_>>,
    cancelled: Cancelled<'_>,
    progress: &mut impl FnMut(usize, Phase, u64, u64),
) -> Result<Outcomes, Error> {
    let (head_len, total) = (shared.head_len, shared.total);
    let mut tail = File::open(shared.tail)
        .map_err(|e| Error::io(format!("opening {}", shared.tail.display()), e))?;
    tail.seek(SeekFrom::Start(head_len))
        .map_err(|e| Error::io(format!("reading {}", shared.tail.display()), e))?;
    let tail_len = total - head_len;
    let read_context = format!("reading {}", shared.tail.display());

    thread::scope(|scope| {
        let (events, events_in) = channel::<(usize, Phase, u64)>();
        let mut senders = Vec::new();
        let mut handles = Vec::new();
        for Writer {
            index,
            out,
            head,
            compare,
            image,
            target,
            disk_len,
        } in writers
        {
            let (sender, receiver) = sync_channel::<Arc<Vec<u8>>>(IN_FLIGHT);
            senders.push(sender);
            let (marks_out, marks) = channel::<u64>();
            let (rest_checked_out, rest_checked) = channel::<()>();
            let (start_written_out, start_written) = channel::<()>();
            let writer_events = events.clone();
            let writer = scope.spawn(move || {
                let writer = Writer {
                    index,
                    out,
                    head,
                    compare,
                    image,
                    target,
                    disk_len,
                };
                let signals = Signals {
                    marks: marks_out,
                    rest_checked,
                    start_written: start_written_out,
                };
                write_target(writer, receiver, shared, &writer_events, &signals)
            });

            let checker_events = events.clone();
            let checker = scope.spawn(move || {
                let checking = Checking {
                    index,
                    target,
                    total,
                    marks,
                    rest_checked: rest_checked_out,
                    start_written,
                };
                check_target(checking, &checker_events)
            });
            handles.push((index, writer, checker));
        }
        drop(events);
        let reader = scope
            .spawn(move || read_blocks(tail, tail_len, false, &read_context, senders, cancelled));

        // Ends when every writer and checker is done, because each holds a sender of the events.
        for (index, phase, done) in events_in {
            progress(index, phase, done, total);
        }
        let read = join(reader);
        let outcomes = handles
            .into_iter()
            .map(|(index, writer, checker)| (index, join(writer), join(checker)))
            .collect();
        read.map(|()| outcomes)
    })
}

/// How a writer and the checker of its target keep in step.
struct Signals {
    /// How far the target is flushed; `u64::MAX` once all but the [`START`] is.
    marks: Sender<u64>,
    /// The checker has read back all but the start.
    rest_checked: Receiver<()>,
    /// The start is written and flushed.
    start_written: Sender<()>,
}

/// Writes one target from the blocks of `blocks` after its own start, flushing now and then and
/// telling the checker of the target how far it can read. The [`START`] goes on last, once the
/// checker has read back the rest. Returns what was written, with the image's SHA-256, and the
/// digest the checker must find: of the bytes after the start, then the start.
fn write_target(
    writer: Writer<'_>,
    blocks: Receiver<Arc<Vec<u8>>>,
    shared: &Shared<'_>,
    events: &Sender<(usize, Phase, u64)>,
    signals: &Signals,
) -> Result<(Written, String), Error> {
    let Writer {
        index,
        mut out,
        head,
        compare,
        image,
        target,
        disk_len,
    } = writer;
    let (head_len, total) = (shared.head_len, shared.total);
    let write_error = |e| Error::io(format!("writing to {}", target.display()), e);
    let flush_error = |e| Error::io(format!("flushing {}", target.display()), e);
    let mut hash = Sha256::new();
    let mut put = Put::new(compare, total.min(START));
    let mut start = Start::new(total);
    // The last byte is reported only after the final flush, so the end of the writing means flushed.
    let reported = |done: u64| done.min(total - 1);
    if let Some(mut head) = head {
        let mut buffer = vec![0_u8; BLOCK];
        let mut done = 0_u64;
        while done < head_len {
            if (shared.cancelled)() {
                return Err(Error::Cancelled);
            }
            let want = block_len(head_len - done);
            head.read_exact(&mut buffer[..want])
                .map_err(|e| Error::io(format!("reading {}", image.display()), e))?;
            hash.update(&buffer[..want]);
            let data = start.hold(done, &buffer[..want], want);
            put.block(&mut out, done, &data).map_err(write_error)?;
            done += want as u64;
            let _ = events.send((index, Phase::Writing, reported(done)));
        }
    }
    let tail_len = total - head_len;
    let mut before = 0_u64;
    let mut unflushed = 0_u64;
    let (done, hash) = consume_all(blocks, tail_len, hash, |block, done| {
        let real = usize::try_from(done - before).unwrap_or(block.len());
        let data = start.hold(head_len + before, block, real);
        put.block(&mut out, head_len + before, &data)
            .map_err(write_error)?;
        unflushed += done - before;
        before = done;
        let _ = events.send((index, Phase::Writing, reported(head_len + done)));
        if unflushed >= FLUSH_EVERY {
            flush(&out).map_err(flush_error)?;
            unflushed = 0;
            let _ = signals
                .marks
                .send((head_len + done).saturating_sub(CHECK_LAG));
        }
        Ok(())
    })?;
    if done != tail_len {
        return Err(write_error(io::ErrorKind::UnexpectedEof.into()));
    }
    flush(&out).map_err(flush_error)?;
    let _ = signals.marks.send(u64::MAX);
    // Windows resets the stick when the start goes on, which would fail a read-back still going on.
    // A checker that failed says nothing; its error is the one told and the start is written anyway.
    let _ = signals.rest_checked.recv();
    // An image on a bigger disk gets its backup table at the end, before the primary goes on.
    if let Some(backup) = disk_len.and_then(|len| start.relocate_backup(total, len)) {
        out.seek(SeekFrom::Start(backup.offset))
            .map_err(write_error)?;
        out.write_all(&backup.bytes).map_err(write_error)?;
        flush(&out).map_err(flush_error)?;
    }
    out.seek(SeekFrom::Start(0)).map_err(write_error)?;
    out.write_all(&start.bytes).map_err(write_error)?;
    flush(&out).map_err(flush_error)?;
    // Told before the checker is let go, so the end of the checking is never reported before the writing's.
    let _ = events.send((index, Phase::Writing, total));
    let _ = signals.start_written.send(());
    let written = Written {
        sha256: hex(&hash.finalize()),
        unchanged: put.unchanged,
    };
    Ok((written, start.check_digest()))
}

/// The [`START`] of an image while it is written: kept aside, and zeros on the target meanwhile.
struct Start {
    len: u64,
    /// The start of the image, padded to whole sectors.
    bytes: Vec<u8>,
    /// The image bytes after the start, in order; the start is added at the end.
    check: Sha256,
}

impl Start {
    fn new(total: u64) -> Self {
        let len = total.min(START);
        let padded = usize::try_from(len).map_or(0, |len| len.next_multiple_of(SECTOR));
        Self {
            len,
            bytes: vec![0; padded],
            check: Sha256::new(),
        }
    }

    /// What goes on the target at `offset` for `data`, whose first `real` bytes are the image and
    /// the rest padding: the bytes inside the start are kept for later and written as zeros now.
    fn hold<'a>(&mut self, offset: u64, data: &'a [u8], real: usize) -> Cow<'a, [u8]> {
        let inside = usize::try_from(self.len.saturating_sub(offset))
            .unwrap_or(usize::MAX)
            .min(data.len());
        if inside < real {
            self.check.update(&data[inside..real]);
        }
        if inside == 0 {
            return Cow::Borrowed(data);
        }
        // Below `self.len`, which is at most START.
        let from = usize::try_from(offset).unwrap_or(0);
        let kept = inside.min(real);
        self.bytes[from..from + kept].copy_from_slice(&data[..kept]);
        let mut zeroed = data.to_vec();
        zeroed[..inside].fill(0);
        Cow::Owned(zeroed)
    }

    /// Moves the backup partition table of the image to the end of a disk of `disk_len` bytes. The
    /// start kept here changes with it, so the checker finds the primary header as written.
    fn relocate_backup(&mut self, image_len: u64, disk_len: u64) -> Option<crate::gpt::Backup> {
        crate::gpt::relocate_backup(&mut self.bytes, image_len, disk_len)
    }

    /// The digest the checker must find: the bytes after the start, then the start.
    fn check_digest(mut self) -> String {
        let len = usize::try_from(self.len).unwrap_or(0);
        self.check.update(&self.bytes[..len]);
        hex(&self.check.finalize())
    }
}

/// What the checker of one target reads, and how it keeps in step with the writer.
struct Checking<'a> {
    index: usize,
    target: &'a Path,
    total: u64,
    marks: Receiver<u64>,
    rest_checked: Sender<()>,
    start_written: Receiver<()>,
}

/// Reads back all of a target but its [`START`] behind the writer, then the start once the writer
/// has put it on. Returns the digest of those bytes in that order.
fn check_target(
    checking: Checking<'_>,
    events: &Sender<(usize, Phase, u64)>,
) -> Result<String, Error> {
    let Checking {
        index,
        target,
        total,
        marks,
        rest_checked,
        start_written,
    } = checking;
    let context = format!("reading back {}", target.display());
    let start_len = total.min(START);
    let mut file =
        File::open(target).map_err(|e| Error::io(format!("reopening {}", target.display()), e))?;
    file.seek(SeekFrom::Start(start_len))
        .map_err(|e| Error::io(&context, e))?;
    let source = Trailing {
        file,
        position: start_len,
        flushed: 0,
        marks,
    };
    let mut hash = stream_hash(source, total - start_len, true, &context, |_, done| {
        let _ = events.send((index, Phase::Verifying, (start_len + done).min(total - 1)));
        Ok(())
    })?;
    let _ = rest_checked.send(());
    // The writer ended without writing the start, so it failed; its error is the one told.
    start_written
        .recv()
        .map_err(|_| Error::io(&context, io::ErrorKind::BrokenPipe.into()))?;
    let start = read_start(target, start_len).map_err(|e| Error::io(&context, e))?;
    hash.update(&start);
    let _ = events.send((index, Phase::Verifying, total));
    Ok(hex(&hash.finalize()))
}

/// Reads the first `len` bytes of `target`. Windows resets a stick while it reads the partition
/// tables that were just written ("The device is not ready"), so a failed read is tried again.
fn read_start(target: &Path, len: u64) -> io::Result<Vec<u8>> {
    let len = usize::try_from(len).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    // A raw device is read in whole sectors; the start was written padded to them.
    let padded = len.next_multiple_of(SECTOR);
    let mut attempt = 1;
    loop {
        let read = File::open(target).and_then(|mut file| {
            let mut bytes = vec![0_u8; padded];
            file.read_exact(&mut bytes).map(|()| {
                bytes.truncate(len);
                bytes
            })
        });
        match read {
            Ok(bytes) => return Ok(bytes),
            Err(e) if attempt >= START_READS => return Err(e),
            Err(_) => {
                attempt += 1;
                thread::sleep(Duration::from_millis(500));
            }
        }
    }
}

/// Makes the system hand what was written to the target. A raw device on macOS (`/dev/rdiskN`)
/// has no cache to flush and answers fsync with ENOTTY, so that is no failure there.
fn flush(out: &File) -> io::Result<()> {
    const ENOTTY: i32 = 25;
    match out.sync_all() {
        Err(e) if cfg!(target_os = "macos") && e.raw_os_error() == Some(ENOTTY) => Ok(()),
        result => result,
    }
}

/// How many blocks of the shared rest a target is asked about to tell whether it already holds
/// the image.
const PROBES: u64 = 8;

/// Whether `out` already holds the image: a few blocks spread over the rest of the image, which is
/// what a stick that was written with another stick's image of the same base looks like, are read
/// from `out` and from the shared rest and found equal. The start is not asked about, as it is the
/// part that differs. When `out` is new, short or something else, the answer is no and every block
/// is written. Any error is a no, too.
fn holds_the_image(out: &mut File, tail: &Path, head_len: u64, total: u64) -> bool {
    let tail_blocks = (total - head_len).div_ceil(BLOCK as u64);
    if tail_blocks < 2 {
        return false;
    }
    let asked = PROBES.min(tail_blocks - 1);
    let Ok(mut tail) = File::open(tail) else {
        return false;
    };
    let mut wanted = vec![0_u8; BLOCK];
    let mut held = vec![0_u8; BLOCK];
    (0..asked).all(|n| {
        // The middle of each of `asked` equal parts of the blocks that are not the last.
        let block = (2 * n + 1) * (tail_blocks - 1) / (2 * asked);
        let offset = head_len + block * BLOCK as u64;
        tail.seek(SeekFrom::Start(offset)).is_ok()
            && tail.read_exact(&mut wanted).is_ok()
            && out.seek(SeekFrom::Start(offset)).is_ok()
            && out.read_exact(&mut held).is_ok()
            && wanted == held
    })
}

/// Puts blocks on a target, sparing the ones it already holds.
struct Put {
    /// A buffer to read what the target holds into, when blocks are compared.
    held: Option<Vec<u8>>,
    /// Bytes that were already there, not counting the start, which is written again at the end.
    unchanged: u64,
    /// How many bytes at the beginning of the target are the start.
    start_len: u64,
}

impl Put {
    fn new(compare: bool, start_len: u64) -> Self {
        Self {
            held: compare.then(Vec::new),
            unchanged: 0,
            start_len,
        }
    }

    /// Writes `data` at `offset` of `out`. When the target is compared with the image and holds
    /// exactly these bytes there, writes nothing. A target that ends before the block, or holds
    /// something else, is written.
    fn block(&mut self, out: &mut File, offset: u64, data: &[u8]) -> io::Result<()> {
        let Some(held) = self.held.as_mut() else {
            // Every block follows the one before, so the file is at `offset` already.
            return out.write_all(data);
        };
        held.resize(data.len(), 0);
        out.seek(SeekFrom::Start(offset))?;
        if read_up_to(out, held)? == data.len() && held[..] == *data {
            let inside = self.start_len.saturating_sub(offset).min(data.len() as u64);
            self.unchanged += data.len() as u64 - inside;
            return Ok(());
        }
        out.seek(SeekFrom::Start(offset))?;
        out.write_all(data)
    }
}

/// Reads until `buffer` is full or the file ends; returns how many bytes were read.
fn read_up_to(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

fn join<T>(handle: ScopedJoinHandle<'_, T>) -> T {
    match handle.join() {
        Ok(value) => value,
        Err(panic) => std::panic::resume_unwind(panic),
    }
}

/// Reads `total` bytes from `source` in blocks and sends every block to every sender. A sender
/// whose receiver is gone is dropped, and reading stops when none is left.
///
/// Each block is padded with zeros to a whole sector. With `read_padded` the padding is read from
/// `source` too (a target that was written padded); without it the padding is made here.
fn read_blocks<R: Read>(
    mut source: R,
    total: u64,
    read_padded: bool,
    read_context: &str,
    mut senders: Vec<SyncSender<Arc<Vec<u8>>>>,
    cancelled: Cancelled<'_>,
) -> Result<(), Error> {
    let mut done = 0_u64;
    while done < total && !senders.is_empty() {
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let want = block_len(total - done);
        let padded = want.next_multiple_of(SECTOR);
        let mut block = vec![0_u8; padded];
        let read_len = if read_padded { padded } else { want };
        source
            .read_exact(&mut block[..read_len])
            .map_err(|e| Error::io(read_context, e))?;
        done += want as u64;
        let block = Arc::new(block);
        senders.retain(|sender| sender.send(Arc::clone(&block)).is_ok());
    }
    Ok(())
}

/// Gives `consume` every block the reader sends, with the bytes done so far, and adds the bytes of
/// the image in each block, without the padding, to `hash`. Returns the number of bytes and the
/// hash. Stops at the first error of `consume`; `receiver` is dropped then, which lets a reader
/// that waits to send go on without this one.
fn consume_all(
    receiver: Receiver<Arc<Vec<u8>>>,
    total: u64,
    mut hash: Sha256,
    mut consume: impl FnMut(&[u8], u64) -> Result<(), Error>,
) -> Result<(u64, Sha256), Error> {
    let mut done = 0_u64;
    for block in receiver {
        let want = block_len(total - done);
        hash.update(&block[..want]);
        done += want as u64;
        consume(&block, done)?;
    }
    Ok((done, hash))
}

/// Reads `total` bytes from `source` on a second thread while `consume` works on the previous block
/// on the calling thread. Returns the SHA-256 of the bytes as hex, and only when every byte went
/// through: when `consume` fails its error is returned, and when the reading fails or stops short,
/// that is.
#[cfg(test)]
fn stream<R: Read + Send>(
    source: R,
    total: u64,
    read_padded: bool,
    read_context: &str,
    consume: impl FnMut(&[u8], u64) -> Result<(), Error>,
) -> Result<String, Error> {
    stream_hash(source, total, read_padded, read_context, consume).map(|hash| hex(&hash.finalize()))
}

/// Like `stream`, and returns the hash itself so more bytes can be added to it.
fn stream_hash<R: Read + Send>(
    source: R,
    total: u64,
    read_padded: bool,
    read_context: &str,
    consume: impl FnMut(&[u8], u64) -> Result<(), Error>,
) -> Result<Sha256, Error> {
    thread::scope(|scope| {
        let (sender, receiver) = sync_channel(IN_FLIGHT);
        let reader = scope.spawn(move || {
            read_blocks(
                source,
                total,
                read_padded,
                read_context,
                vec![sender],
                NEVER,
            )
        });
        let consumed = consume_all(receiver, total, Sha256::new(), consume);
        let read = join(reader);
        let (done, hash) = consumed?;
        read?;
        if done == total {
            Ok(hash)
        } else {
            Err(Error::io(read_context, io::ErrorKind::UnexpectedEof.into()))
        }
    })
}

/// How many bytes of the image the next block holds, with `left` bytes still to go.
fn block_len(left: u64) -> usize {
    usize::try_from(left).map_or(BLOCK, |left| left.min(BLOCK))
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02x}");
        text
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A reader of `length` bytes that all have the value `value`.
    fn bytes_of(value: u8, length: u64) -> impl Read + Send {
        io::repeat(value).take(length)
    }

    fn sha(value: u8, length: u64) -> String {
        let mut hash = Sha256::new();
        let mut left = length;
        while left > 0 {
            let part = block_len(left);
            hash.update(vec![value; part]);
            left -= part as u64;
        }
        hex(&hash.finalize())
    }

    #[test]
    fn the_start_is_not_counted_as_unchanged_and_is_read_in_whole_sectors() {
        let dir = std::env::temp_dir().join(format!("ck-writer-start-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("zeros.img");
        std::fs::write(&path, vec![0_u8; 2 * BLOCK]).unwrap();

        let mut out = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let mut put = Put::new(true, START);
        put.block(&mut out, 0, &vec![0_u8; BLOCK]).unwrap();
        put.block(&mut out, BLOCK as u64, &vec![0_u8; BLOCK])
            .unwrap();
        assert_eq!(put.unchanged, 2 * BLOCK as u64 - START);

        // 700 bytes on a file of 1024: the read asks for the padded length, keeps 700.
        std::fs::write(&path, vec![5_u8; SECTOR * 2]).unwrap();
        assert_eq!(read_start(&path, 700).unwrap(), vec![5_u8; 700]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn checks_behind_the_writing_and_never_ahead_of_it() {
        // Many blocks, so the checker runs behind the writer through several flushes.
        let dir = std::env::temp_dir().join(format!("ck-writer-overlap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (image, target) = (dir.join("image.img"), dir.join("stick.img"));
        let length = 20 * BLOCK as u64 + 1000;
        std::fs::write(&image, vec![3_u8; usize::try_from(length).unwrap()]).unwrap();

        let mut events = Vec::new();
        let hash = write_image(&image, &target, |phase, done, total| {
            events.push((phase, done, total));
        })
        .unwrap();

        assert_eq!(hash, sha(3, length));
        // What is checked was written before: a check never gets ahead of the writing.
        let mut written = 0;
        for &(phase, done, total) in &events {
            assert_eq!(total, length);
            match phase {
                Phase::Writing => written = written.max(done),
                Phase::Verifying => assert!(done <= written),
            }
        }
        assert!(events.contains(&(Phase::Writing, length, length)));
        assert_eq!(events.last().unwrap(), &(Phase::Verifying, length, length));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn hashes_every_byte_and_hands_over_whole_sectors() {
        let total = 2 * BLOCK as u64 + 1000;
        let mut seen = 0_u64;
        let mut blocks = Vec::new();
        let hash = stream(
            bytes_of(7, total),
            total,
            false,
            "reading",
            |block, done| {
                assert_eq!(block.len() % SECTOR, 0);
                blocks.push(block.len());
                seen = done;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(hash, sha(7, total));
        assert_eq!(seen, total);
        assert_eq!(blocks, vec![BLOCK, BLOCK, 1024]);
    }

    #[test]
    fn a_failing_consumer_stops_the_reading_and_its_error_is_returned() {
        // Many more blocks than the channel holds, so the reader is blocked when the error comes.
        let total = 40 * BLOCK as u64;
        let mut calls = 0;
        let error = stream(bytes_of(1, total), total, false, "reading", |_, _| {
            calls += 1;
            if calls == 2 {
                Err(Error::io("writing", io::ErrorKind::StorageFull.into()))
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        assert!(matches!(&error, Error::Io { context, .. } if context == "writing"));
        assert_eq!(calls, 2);
    }

    #[test]
    fn a_source_that_ends_early_is_an_error_and_never_a_hash() {
        let total = 5 * BLOCK as u64;
        let mut seen = 0;
        let result = stream(
            bytes_of(1, total - 3),
            total,
            false,
            "reading",
            |_, done| {
                seen = done;
                Ok(())
            },
        );
        assert!(matches!(&result, Err(Error::Io { context, .. }) if context == "reading"));
        assert!(seen < total);
    }

    #[test]
    fn padding_is_read_from_a_padded_source() {
        // A target written padded holds 1024 bytes for an image of 1000.
        let hash = stream(bytes_of(9, 1024), 1000, true, "reading", |block, done| {
            assert_eq!((block.len(), done), (1024, 1000));
            Ok(())
        })
        .unwrap();
        assert_eq!(hash, sha(9, 1000));
    }

    #[test]
    fn a_receiver_that_goes_away_does_not_stop_the_others() {
        let total = 10 * BLOCK as u64;
        let (gone, gone_receiver) = sync_channel(IN_FLIGHT);
        let (kept, kept_receiver) = sync_channel(IN_FLIGHT);
        drop(gone_receiver);
        let hash = thread::scope(|scope| {
            let reader = scope.spawn(move || {
                read_blocks(
                    bytes_of(5, total),
                    total,
                    false,
                    "r",
                    vec![gone, kept],
                    NEVER,
                )
            });
            let (done, hash) =
                consume_all(kept_receiver, total, Sha256::new(), |_, _| Ok(())).unwrap();
            assert_eq!(done, total);
            join(reader).unwrap();
            hex(&hash.finalize())
        });
        assert_eq!(hash, sha(5, total));
    }

    mod disks {
        use super::*;
        use crate::backend::fake::Fake;
        use crate::disk::prepare_with;

        fn stick() -> crate::Disk {
            crate::Disk {
                number: 5,
                friendly_name: Some("Stick".into()),
                serial_number: Some("S1".into()),
                device_path: Some("/dev/fake5".into()),
                size: 64 * 1024 * 1024,
                bus_type: "USB".into(),
                is_system: false,
                is_boot: false,
                blocked: None,
            }
        }

        fn image(dir: &Path) -> PathBuf {
            let path = dir.join("image.img");
            std::fs::write(&path, vec![9_u8; 3 * 1024 * 1024 + 700]).unwrap();
            path
        }

        #[test]
        fn a_prepared_disk_is_written_through_the_backend_and_read_back() {
            let dir = tempfile::tempdir().unwrap();
            let backend = Fake::new(dir.path().join("raw"), vec![stick()]);
            let disk = stick();
            let image = image(dir.path());
            std::fs::write(backend.raw_path(5), b"").unwrap();

            prepare_with(&backend, &disk, 1000, false).unwrap();
            assert_eq!(backend.prepared(), [5]);
            let results = write_disk_images_with(
                &backend,
                &[(image.clone(), backend.raw_path(5))],
                &[disk],
                NEVER,
                |_, _, _, _| {},
            )
            .unwrap();
            assert!(results[0].is_ok());
            let written = std::fs::read(backend.raw_path(5)).unwrap();
            assert_eq!(
                &written[..3 * 1024 * 1024 + 700],
                &std::fs::read(&image).unwrap()[..]
            );
        }

        #[test]
        fn the_backup_partition_table_goes_to_the_end_of_a_bigger_disk() {
            let dir = tempfile::tempdir().unwrap();
            let backend = Fake::new(dir.path().join("raw"), vec![stick()]);
            let sectors = 12_288_u64;
            let mut bytes = vec![0_u8; usize::try_from(sectors * 512).unwrap()];
            let start = crate::gpt::tests::image_start(sectors);
            bytes[..start.len()].copy_from_slice(&start);
            let image = dir.path().join("gpt.img");
            std::fs::write(&image, &bytes).unwrap();
            std::fs::write(backend.raw_path(5), b"").unwrap();
            let results = write_disk_images_with(
                &backend,
                &[(image, backend.raw_path(5))],
                &[stick()],
                NEVER,
                |_, _, _, _| {},
            )
            .unwrap();
            assert!(results[0].is_ok(), "{:?}", results[0]);
            let disk = std::fs::read(backend.raw_path(5)).unwrap();
            assert_eq!(disk.len(), 64 * 1024 * 1024);
            let header = &disk[disk.len() - 512..];
            assert_eq!(&header[..8], b"EFI PART");
            let last = (disk.len() / 512 - 1) as u64;
            assert_eq!(u64::from_le_bytes(header[24..32].try_into().unwrap()), last);
            assert_eq!(
                u64::from_le_bytes(disk[512 + 32..512 + 40].try_into().unwrap()),
                last
            );
        }

        #[test]
        fn a_cancelled_write_stops_before_the_image_is_read_and_says_so() {
            let dir = tempfile::tempdir().unwrap();
            let backend = Fake::new(dir.path().join("raw"), vec![stick()]);
            let image = image(dir.path());
            std::fs::write(backend.raw_path(5), b"").unwrap();

            let error = write_disk_images_with(
                &backend,
                &[(image, backend.raw_path(5))],
                &[stick()],
                &|| true,
                |_, _, _, _| {},
            )
            .unwrap_err();
            assert!(matches!(error, Error::Cancelled), "{error}");
            // Nothing of the image reached the fake disk.
            assert_eq!(std::fs::read(backend.raw_path(5)).unwrap(), b"");
        }

        #[test]
        fn a_write_cancelled_half_way_ends_with_the_cancel_and_not_with_a_check_error() {
            let dir = tempfile::tempdir().unwrap();
            let backend = Fake::new(dir.path().join("raw"), vec![stick()]);
            let image = dir.path().join("big.img");
            std::fs::write(&image, vec![4_u8; 10 * BLOCK]).unwrap();
            std::fs::write(backend.raw_path(5), b"").unwrap();

            // Says yes from the fourth question on, whatever the threads do meanwhile.
            let asked = std::sync::atomic::AtomicUsize::new(0);
            let error = write_disk_images_with(
                &backend,
                &[(image, backend.raw_path(5))],
                &[stick()],
                &|| asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 3,
                |_, _, _, _| {},
            )
            .unwrap_err();
            assert!(matches!(error, Error::Cancelled), "{error}");
        }

        #[test]
        fn the_partition_tables_go_on_only_after_the_rest_of_the_image() {
            // Windows resets a stick it cannot take offline as soon as a partition table is on it,
            // which failed the write half way with "The device is not ready".
            let dir = tempfile::tempdir().unwrap();
            let backend = Fake::new(dir.path().join("raw"), vec![stick()]);
            let image = dir.path().join("big.img");
            std::fs::write(&image, vec![4_u8; 10 * BLOCK]).unwrap();
            std::fs::write(backend.raw_path(5), b"").unwrap();

            let asked = std::sync::atomic::AtomicUsize::new(0);
            let error = write_disk_images_with(
                &backend,
                &[(image, backend.raw_path(5))],
                &[stick()],
                &|| asked.fetch_add(1, std::sync::atomic::Ordering::Relaxed) >= 3,
                |_, _, _, _| {},
            )
            .unwrap_err();
            assert!(matches!(error, Error::Cancelled), "{error}");
            let written = std::fs::read(backend.raw_path(5)).unwrap();
            let start = usize::try_from(START).unwrap();
            assert!(
                written.len() > start,
                "only {} bytes written",
                written.len()
            );
            assert!(written[..start].iter().all(|&byte| byte == 0));
            assert!(written[start..].iter().all(|&byte| byte == 4));
        }

        #[test]
        fn a_disk_that_changed_since_it_was_listed_is_never_opened() {
            let dir = tempfile::tempdir().unwrap();
            let mut replaced = stick();
            replaced.serial_number = Some("OTHER".into());
            let backend = Fake::new(dir.path().join("raw"), vec![replaced]);
            let image = image(dir.path());
            std::fs::write(backend.raw_path(5), b"keep").unwrap();

            let error = write_disk_images_with(
                &backend,
                &[(image, backend.raw_path(5))],
                &[stick()],
                NEVER,
                |_, _, _, _| {},
            )
            .unwrap_err();
            assert!(matches!(error, Error::Prepare { number: 5, .. }), "{error}");
            assert_eq!(std::fs::read(backend.raw_path(5)).unwrap(), b"keep");
        }

        #[test]
        fn a_refused_disk_is_not_prepared() {
            let dir = tempfile::tempdir().unwrap();
            let backend = Fake::new(dir.path().join("raw"), vec![stick()]);
            let mut system = stick();
            system.is_system = true;
            let error = prepare_with(&backend, &system, 1000, false).unwrap_err();
            assert!(matches!(error, Error::Refused { number: 5, .. }));
            assert_eq!(backend.prepared(), Vec::<u32>::new());
        }

        #[test]
        fn the_path_must_be_the_one_of_the_prepared_disk() {
            let dir = tempfile::tempdir().unwrap();
            let backend = Fake::new(dir.path().join("raw"), vec![stick()]);
            let image = image(dir.path());
            let other = dir.path().join("elsewhere.img");

            let error = write_disk_images_with(
                &backend,
                &[(image, other.clone())],
                &[stick()],
                NEVER,
                |_, _, _, _| {},
            )
            .unwrap_err();
            assert!(matches!(error, Error::Prepare { .. }));
            assert!(!other.exists());
        }
    }
}
