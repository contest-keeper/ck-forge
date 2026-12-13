//! Hub-selected documents are verified once and streamed into each stick image in the batch.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use ck_image::{find_config, read_config_file, read_partitions};
use ck_protocol::{
    DocPackage, FileTarget, MAX_DOC_PACKAGES, MAX_DOCS_ARCHIVE_BYTES, MAX_STICK_FILES, StickFile,
    is_valid_doc_name, is_valid_sha256, is_valid_stick_file_name, stored_name,
};
use fatfs::{FileSystem, FsOptions};
use fscommon::{BufStream, StreamSlice};
use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;
use ureq::http::header::{ACCEPT_ENCODING, CONTENT_ENCODING, LOCATION};
use ureq::http::{Response, StatusCode, Uri};

use crate::hub::{HubSession, checked_base};
use crate::hub_images::{hub_get, hub_status, valid_download_location};
use crate::stick_files::{PARTITION_RESERVE, megabytes};
use crate::{Error, Profile};

const DOCS_MARKER: &str = "ck-docs-v1";
const DOCS_ACTION: &str = "prepare contest documents";
const CACHE_KEEP: Duration = Duration::from_hours(30 * 24);
const MAX_PICKS_BYTES: u64 = 64 * 1024;
const PATH_SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

#[derive(Deserialize)]
struct Picks {
    packages: Vec<Pick>,
}

#[derive(Deserialize)]
struct Pick {
    id: String,
    filename: String,
    kind: Kind,
    url: String,
    size: u64,
    sha256: String,
}

#[derive(Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    TarZst,
    Pdf,
    Html,
    Text,
}

impl Kind {
    fn accepts(self, name: &str) -> bool {
        let extension = Path::new(name).extension();
        let has = |suffix: &str| extension.is_some_and(|ext| ext.eq_ignore_ascii_case(suffix));
        match self {
            Self::TarZst => name.to_ascii_lowercase().ends_with(".tar.zst"),
            Self::Pdf => has("pdf"),
            Self::Html => has("html") || has("htm"),
            Self::Text => has("txt"),
        }
    }
}

/// The signed entries and disk-backed archive snapshots for one batch.
#[derive(Default)]
pub struct StickDocs {
    files: Vec<(StickFile, File)>,
}

impl StickDocs {
    /// Downloads and checks the contest's picks and verifies the image has room before adding
    /// entries to the settings. Prepare the profile's ordinary files before calling this.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare(
        hub: &str,
        session: &HubSession,
        profile: &mut Profile,
        base: &Path,
        wallpaper_bytes: u64,
        cache: &Path,
        cancel: &AtomicBool,
        allow_missing: bool,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<Self, Error> {
        let hub = checked_base(hub)?;
        let settings = profile.stick_settings();
        if settings.contest.name.is_empty() {
            return Ok(Self::default());
        }
        let contest = utf8_percent_encode(&settings.contest.name, PATH_SEGMENT);
        let url = session.org_url(hub, &format!("/contests/{contest}/docs"))?;
        let Some(picks) = list_picks(hub, session, &url)? else {
            // A 404 is also a wrong or renamed contest or a Hub without the library: never make
            // a stick without the documents the admin may have picked unless they accepted that.
            return if allow_missing {
                Ok(Self::default())
            } else {
                Err(Error::Hub(format!(
                    "The Hub has no document list for the contest \"{}\" (404). The contest may \
                     be local to Forge, renamed, or the Hub may be out of date. Tick \"Make the \
                     sticks without contest documents\" to go on without documents.",
                    settings.contest.name
                )))
            };
        };
        if picks.is_empty() {
            return Ok(Self::default());
        }
        let ordinary = &profile.settings.files;
        if ordinary.len() + picks.len() > MAX_STICK_FILES {
            return Err(Error::Files(format!(
                "A stick can carry {MAX_STICK_FILES} files including the contest documents."
            )));
        }
        let (room, cluster) = docs_room(base, ordinary, wallpaper_bytes)?;
        // A catalog can claim many large archives. Refuse an impossible selection before pulling
        // down all its bytes; standalone documents may shrink when wrapped and need final sizes.
        let listed_archives = picks
            .iter()
            .filter(|pick| pick.kind == Kind::TarZst)
            .map(|pick| pick.size)
            .sum();
        check_room(listed_archives, room)?;
        fs::create_dir_all(cache).map_err(|e| Error::io("creating the document cache", e))?;
        let mut docs = Self::default();
        let mut packages = Vec::new();
        let mut allocated = 0;
        prune_cache(
            cache,
            &picks.iter().map(|pick| pick.sha256.as_str()).collect(),
        );
        let total = picks.iter().map(|pick| pick.size).sum();
        let mut before = 0;
        for pick in picks {
            let input = open_download(hub, session, &pick, cache, cancel, &mut |done| {
                progress((before + done).min(total), total);
            })?;
            before += pick.size;
            progress(before, total);
            let (archive, size, sha256) = prepare_archive(input, &pick, cache, cancel)?;
            allocated += allocated_bytes(size, cluster);
            // Stop before downloading more once the selection cannot fit.
            if allocated > room {
                return Err(Error::Files(format!(
                    "The documents need at least {} of space on this image, which has {} free.",
                    megabytes(allocated),
                    megabytes(room)
                )));
            }
            let name = format!("docs-{}.tar.zst", pick.id);
            let file = StickFile {
                name: name.clone(),
                target: FileTarget::Docs,
                stored: stored_name(ordinary.len() + docs.files.len() + 1),
                size,
                sha256: sha256.clone(),
            };
            packages.push(DocPackage {
                name: pick.id,
                file: name,
                sha256,
                size,
            });
            docs.files.push((file, archive));
        }
        profile
            .settings
            .files
            .extend(docs.files.iter().map(|(entry, _)| entry.clone()));
        profile.settings.docs = packages;
        Ok(docs)
    }

    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|(entry, _)| entry.size).sum()
    }

    /// Streams the checked archives to the same filenames used in the signed settings.
    pub fn write_to(&self, image: &Path, cancel: &AtomicBool) -> Result<(), Error> {
        if self.files.is_empty() {
            return Ok(());
        }
        let volume = config_volume(image, true)?;
        for (entry, source) in &self.files {
            let mut source = source;
            source
                .rewind()
                .map_err(|e| Error::io("reading the prepared document", e))?;
            let result = {
                let mut target = volume
                    .root_dir()
                    .create_file(&entry.stored)
                    .map_err(|e| Error::io("creating the document on the stick image", e))?;
                target
                    .truncate()
                    .map_err(|e| Error::io("replacing the document on the stick image", e))?;
                let result = transfer(source, &mut target, entry.size, cancel)?;
                target
                    .flush()
                    .map_err(|e| Error::io("saving the document on the stick image", e))?;
                result
            };
            // A cache file may have changed since preflight. Never write that image to the stick.
            if result.0 != entry.size || result.1 != entry.sha256 {
                return Err(invalid_download());
            }
        }
        volume
            .unmount()
            .map_err(|e| Error::io("saving the settings partition", e))
    }
}

const MAX_LIBRARY_BYTES: u64 = 512 * 1024;
const MAX_LIBRARY_DOCS: usize = 500;

/// A file of the Hub's library of documents for sticks, as its catalog lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryDoc {
    pub id: String,
    pub name: String,
    pub filename: String,
    pub size: u64,
    pub languages: Vec<String>,
}

#[derive(Deserialize)]
struct Catalog {
    packages: Vec<CatalogDoc>,
}

#[derive(Deserialize)]
struct CatalogDoc {
    id: String,
    name: String,
    filename: String,
    size: u64,
    #[serde(default)]
    languages: Vec<String>,
}

/// Reads the catalog the Hub answers with. Anything that is not a plain list of valid entries is
/// refused, so a wrong answer is not shown as a library.
fn parse_library(bytes: &[u8]) -> Result<Vec<LibraryDoc>, Error> {
    let invalid = || Error::Hub("The Hub returned an invalid list of documents.".into());
    let catalog: Catalog = serde_json::from_slice(bytes).map_err(|_| invalid())?;
    if catalog.packages.len() > MAX_LIBRARY_DOCS {
        return Err(invalid());
    }
    let mut ids = HashSet::new();
    let mut docs = Vec::new();
    for doc in catalog.packages {
        if !is_valid_doc_name(&doc.id)
            || !is_valid_stick_file_name(&doc.filename)
            || doc.name.is_empty()
            || doc.name.len() > 200
            || doc.languages.len() > 20
            || !ids.insert(doc.id.clone())
        {
            return Err(invalid());
        }
        docs.push(LibraryDoc {
            id: doc.id,
            name: doc.name,
            filename: doc.filename,
            size: doc.size,
            languages: doc.languages,
        });
    }
    Ok(docs)
}

/// The files the Hub offers for sticks: curated documents and the ones the organization uploaded.
pub fn list_library(hub: &str, session: &HubSession) -> Result<Vec<LibraryDoc>, Error> {
    let hub = checked_base(hub)?;
    let url = session.org_url(hub, "/docs")?;
    let root = url
        .strip_prefix(hub)
        .ok_or_else(|| Error::Hub("The Hub returned an invalid list of documents.".into()))?;
    let answer = hub_get(hub, session, root)?;
    if answer.status() != StatusCode::OK {
        return Err(hub_status(answer.status(), "list the documents"));
    }
    let mut bytes = Vec::new();
    answer
        .into_body()
        .into_reader()
        .take(MAX_LIBRARY_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| Error::Hub("The Hub returned an invalid list of documents.".into()))?;
    if bytes.len() as u64 > MAX_LIBRARY_BYTES {
        return Err(Error::Hub(
            "The Hub returned an invalid list of documents.".into(),
        ));
    }
    parse_library(&bytes)
}

fn list_picks(hub: &str, session: &HubSession, url: &str) -> Result<Option<Vec<Pick>>, Error> {
    let invalid = || Error::Hub("The Hub returned an invalid list of contest documents.".into());
    let root = url.strip_prefix(hub).ok_or_else(invalid)?;
    let answer = hub_get(hub, session, root)?;
    match answer.status() {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND => return Ok(None),
        status => return Err(hub_status(status, DOCS_ACTION)),
    }
    let mut bytes = Vec::new();
    answer
        .into_body()
        .into_reader()
        .take(MAX_PICKS_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid())?;
    if bytes.len() as u64 > MAX_PICKS_BYTES {
        return Err(invalid());
    }
    let picks: Picks = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let mut ids = HashSet::new();
    if picks.packages.len() > MAX_DOC_PACKAGES {
        return Err(invalid());
    }
    for pick in &picks.packages {
        // Only the exact document path below this contest may receive the Hub credential.
        if !is_valid_doc_name(&pick.id)
            || !is_valid_stick_file_name(&pick.filename)
            || !pick.kind.accepts(&pick.filename)
            || !is_valid_sha256(&pick.sha256)
            || !(1..=MAX_DOCS_ARCHIVE_BYTES).contains(&pick.size)
            || pick.url != format!("{root}/{}", pick.id)
            || !ids.insert(&pick.id)
        {
            return Err(invalid());
        }
    }
    Ok(Some(picks.packages))
}

fn storage_get(hub: &str, answer: &Response<ureq::Body>) -> Result<Response<ureq::Body>, Error> {
    let location = answer
        .headers()
        .get(LOCATION)
        .and_then(|value| value.to_str().ok())
        .filter(|url| !url.contains('#'))
        .and_then(|url| url.parse::<Uri>().ok())
        .filter(|url| valid_download_location(hub, url))
        .filter(|url| {
            // Developer Hubs can hand off to a loopback fixture. Live downloads stay in Azure.
            url.scheme_str() == Some("http")
                || url
                    .host()
                    .is_some_and(|host| host.ends_with(".blob.core.windows.net"))
        })
        .ok_or_else(|| Error::Hub("The Hub returned an invalid document download link.".into()))?;
    let storage: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(300)))
        .build()
        .into();
    // The signed storage link authorizes this request by itself.
    let response = storage
        .get(location)
        .header(ACCEPT_ENCODING, "identity")
        .call()
        .map_err(|_| Error::Hub("The contest document storage could not be reached.".into()))?;
    if response.status() != StatusCode::OK {
        return Err(Error::Hub(format!(
            "The contest document storage returned HTTP {}.",
            response.status().as_u16()
        )));
    }
    Ok(response)
}

fn open_download(
    hub: &str,
    session: &HubSession,
    pick: &Pick,
    cache: &Path,
    cancel: &AtomicBool,
    tick: &mut dyn FnMut(u64),
) -> Result<File, Error> {
    let path = cache.join(&pick.sha256);
    if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file())
        && let Ok(mut file) = File::open(&path)
        && checked_transfer(&mut file, io::sink(), pick, cancel).is_ok()
    {
        // A file in use stays young, so pruning counts from the last use.
        let _ = File::options()
            .write(true)
            .open(&path)
            .and_then(|touch| touch.set_modified(SystemTime::now()));
        return Ok(file);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(Error::Files(
            "The document preparation was cancelled.".into(),
        ));
    }
    let answer = hub_get(hub, session, &pick.url)?;
    let answer = match answer.status() {
        StatusCode::FOUND => storage_get(hub, &answer)?,
        StatusCode::OK => answer,
        status => return Err(hub_status(status, DOCS_ACTION)),
    };
    if answer
        .headers()
        .get(CONTENT_ENCODING)
        .is_some_and(|value| value != "identity")
        || answer
            .body()
            .content_length()
            .is_some_and(|length| length != pick.size)
    {
        return Err(invalid_download());
    }
    let mut archive =
        NamedTempFile::new_in(cache).map_err(|e| Error::io("creating a temporary download", e))?;
    let body = Counting {
        input: answer.into_body().into_reader(),
        done: 0,
        tick,
    };
    checked_transfer(body, &mut archive, pick, cancel)?;
    // A concurrent batch may already have this digest. Keep this verified handle even if the
    // path exists, without replacing the other file.
    match archive.persist_noclobber(&path) {
        Ok(file) => Ok(file),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
            let intact = File::open(&path).is_ok_and(|mut cached| {
                checked_transfer(&mut cached, io::sink(), pick, cancel).is_ok()
            });
            if intact {
                return Ok(error.file.into_file());
            }
            // The existing entry is corrupt: replace it with the verified download.
            error
                .file
                .persist(&path)
                .map_err(|e| Error::io("caching the checked document", e.error))
        }
        Err(error) => Err(Error::io("caching the checked document", error.error)),
    }
}

fn invalid_download() -> Error {
    Error::Files("A document does not match the size or SHA-256 listed by the Hub.".into())
}

fn checked_transfer(
    input: impl Read,
    output: impl Write,
    pick: &Pick,
    cancel: &AtomicBool,
) -> Result<(), Error> {
    let (size, sha256) = transfer(input, output, pick.size, cancel)?;
    if size != pick.size || sha256 != pick.sha256 {
        return Err(invalid_download());
    }
    Ok(())
}

fn transfer(
    input: impl Read,
    mut output: impl Write,
    limit: u64,
    cancel: &AtomicBool,
) -> Result<(u64, String), Error> {
    let mut checked = DocumentReader::new(input, limit, cancel);
    io::copy(&mut checked, &mut output).map_err(|e| Error::io("copying a document", e))?;
    Ok(checked.result())
}

struct DocumentReader<'a, R> {
    input: R,
    length: u64,
    limit: u64,
    hash: Sha256,
    cancel: &'a AtomicBool,
}

impl<'a, R> DocumentReader<'a, R> {
    fn new(input: R, limit: u64, cancel: &'a AtomicBool) -> Self {
        Self {
            input,
            length: 0,
            limit,
            hash: Sha256::new(),
            cancel,
        }
    }

    fn result(self) -> (u64, String) {
        (self.length, hex::encode(self.hash.finalize()))
    }
}

impl<R: Read> Read for DocumentReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(io::Error::other("the document preparation was cancelled"));
        }
        let size = self.input.read(buf)?;
        self.length += size as u64;
        if self.length > self.limit {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the document exceeds its listed size",
            ));
        }
        self.hash.update(&buf[..size]);
        Ok(size)
    }
}

struct HashingWriter<W> {
    out: W,
    length: u64,
    hash: Sha256,
}

impl<W> HashingWriter<W> {
    fn new(out: W) -> Self {
        Self {
            out,
            length: 0,
            hash: Sha256::new(),
        }
    }

    fn result(self) -> (u64, String) {
        (self.length, hex::encode(self.hash.finalize()))
    }
}

impl<W: Write> Write for HashingWriter<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let size = self.out.write(buf)?;
        self.length += size as u64;
        self.hash.update(&buf[..size]);
        Ok(size)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// Reports how many bytes have been read so far.
struct Counting<'a, R> {
    input: R,
    done: u64,
    tick: &'a mut dyn FnMut(u64),
}

impl<R: Read> Read for Counting<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let size = self.input.read(buf)?;
        self.done += size as u64;
        (self.tick)(self.done);
        Ok(size)
    }
}

/// Removes cache files not used for `CACHE_KEEP` that no pick of this batch needs. Best effort:
/// a file another batch has open stays readable on unix and refuses deletion on Windows.
fn prune_cache(cache: &Path, keep: &HashSet<&str>) {
    let Ok(entries) = fs::read_dir(cache) else {
        return;
    };
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .ok()
            .filter(fs::Metadata::is_file)
            .and_then(|meta| meta.modified().ok())
            .is_some_and(|time| time.elapsed().is_ok_and(|age| age > CACHE_KEEP));
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if old && is_valid_sha256(&name) && !keep.contains(name.as_ref()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn prepare_archive(
    mut input: File,
    pick: &Pick,
    cache: &Path,
    cancel: &AtomicBool,
) -> Result<(File, u64, String), Error> {
    input
        .rewind()
        .map_err(|e| Error::io("reading the checked document", e))?;
    if pick.kind == Kind::TarZst {
        let mut magic = [0; 4];
        if input.read_exact(&mut magic).is_err() || magic != [0x28, 0xb5, 0x2f, 0xfd] {
            return Err(Error::Files(
                "The selected document is not a zstd archive.".into(),
            ));
        }
        return Ok((input, pick.size, pick.sha256.clone()));
    }
    let make = |e| Error::io("packaging a standalone document", e);
    let mut archive = tempfile::tempfile_in(cache).map_err(make)?;
    let encoder =
        zstd::stream::write::Encoder::new(HashingWriter::new(&mut archive), 3).map_err(make)?;
    let mut tar = tar::Builder::new(encoder);
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Regular);
    header.set_mode(0o644);
    header.set_size(pick.size);
    let mut checked = DocumentReader::new(input, pick.size, cancel);
    tar.append_data(&mut header, &pick.filename, &mut checked)
        .map_err(make)?;
    let (length, digest) = checked.result();
    if length != pick.size || digest != pick.sha256 {
        return Err(invalid_download());
    }
    // Hashed while it is written: no second pass over the packaged archive.
    let (size, digest) = tar
        .into_inner()
        .map_err(make)?
        .finish()
        .map_err(make)?
        .result();
    if size > MAX_DOCS_ARCHIVE_BYTES {
        return Err(Error::Files(
            "A packaged document exceeds the 512 MiB archive limit.".into(),
        ));
    }
    archive.rewind().map_err(make)?;
    Ok((archive, size, digest))
}

type ConfigVolume = FileSystem<BufStream<StreamSlice<File>>>;

fn config_volume(image: &Path, writable: bool) -> Result<ConfigVolume, Error> {
    let open = |e| Error::io("opening the settings partition for documents", e);
    let mut file = OpenOptions::new()
        .read(true)
        .write(writable)
        .open(image)
        .map_err(open)?;
    let parts = read_partitions(&mut file)?;
    let partition = find_config(&parts)
        .filter(|part| {
            file.metadata()
                .is_ok_and(|meta| part.end_byte() <= meta.len())
        })
        .ok_or_else(unsupported)?;
    let slice =
        StreamSlice::new(file, partition.start_byte(), partition.end_byte()).map_err(open)?;
    FileSystem::new(BufStream::new(slice), FsOptions::new()).map_err(open)
}

fn unsupported() -> Error {
    Error::Files(
        "This image does not support contest documents. Choose a newer Keeper OS image.".into(),
    )
}

fn docs_room(image: &Path, ordinary: &[StickFile], wallpaper: u64) -> Result<(u64, u64), Error> {
    if !read_config_file(image, DOCS_MARKER).is_ok_and(|marker| marker == b"1\n") {
        return Err(unsupported());
    }
    let volume = config_volume(image, false)?;
    let stats = volume
        .stats()
        .map_err(|e| Error::io("checking the settings partition free space", e))?;
    let cluster = u64::from(stats.cluster_size());
    let regular: u64 = ordinary
        .iter()
        .map(|file| allocated_bytes(file.size, cluster))
        .sum();
    let reserved = regular
        .saturating_add(allocated_bytes(wallpaper, cluster))
        .saturating_add(PARTITION_RESERVE);
    Ok((
        u64::from(stats.free_clusters())
            .saturating_mul(cluster)
            .saturating_sub(reserved),
        cluster,
    ))
}

fn allocated_bytes(bytes: u64, cluster: u64) -> u64 {
    bytes.div_ceil(cluster).saturating_mul(cluster)
}

fn check_room(bytes: u64, room: u64) -> Result<(), Error> {
    if bytes > room {
        return Err(Error::Files(format!(
            "The documents weigh {} and this image has room for {}.",
            megabytes(bytes),
            megabytes(room)
        )));
    }
    Ok(())
}

#[cfg(test)]
mod library_tests {
    use super::*;

    #[test]
    fn the_library_list_refuses_anything_but_valid_entries() {
        let good = r#"{"packages":[{"id":"abc","name":"C++","filename":"cpp.tar.zst","size":5,"languages":["C++"]}]}"#;
        let docs = parse_library(good.as_bytes()).expect("valid");
        assert_eq!(docs[0].name, "C++");
        for bad in [
            "[]",
            r#"{"packages":[{"id":"../x","name":"n","filename":"a.pdf","size":1}]}"#,
            r#"{"packages":[{"id":"a","name":"","filename":"a.pdf","size":1}]}"#,
            r#"{"packages":[{"id":"a","name":"n","filename":"../a.pdf","size":1}]}"#,
            r#"{"packages":[{"id":"a","name":"n","filename":"a.pdf","size":1},{"id":"a","name":"n","filename":"b.pdf","size":2}]}"#,
        ] {
            assert!(parse_library(bad.as_bytes()).is_err(), "{bad}");
        }
    }
}
