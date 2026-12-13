//! Downloads the published Keeper OS images through the signed-in Hub.

use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tempfile::NamedTempFile;
use ureq::http::header::{ACCEPT_ENCODING, AUTHORIZATION, CONTENT_ENCODING, LOCATION, RANGE};
use ureq::http::{Response, StatusCode, Uri};

use crate::hub::{HubSession, agent, checked_base};
use crate::{Error, folder_of, import_image_cancellable};

const MAX_CATALOGUE_BYTES: u64 = 1024 * 1024;
const MAX_IMAGES: usize = 200;
// The importer caps the raw image at 32 GiB. Allow for archive overhead.
const MAX_ARCHIVE_BYTES: u64 = 33 * 1024 * 1024 * 1024;
// One connection reads slowly from far-away storage, so the file is fetched in several parts at once.
const CONNECTIONS: u64 = 8;
// Splitting a file smaller than this per connection gains nothing.
const MIN_PART_BYTES: u64 = 16 * 1024 * 1024;

/// One part for each connection, so every request is made at the start: the storage link lasts only
/// minutes, and a request made after that is refused.
fn part_size(size: u64) -> u64 {
    size.div_ceil(CONNECTIONS).max(MIN_PART_BYTES)
}

#[derive(Debug, Deserialize, Serialize)]
pub struct HubImage {
    pub id: String,
    pub name: String,
    pub version: String,
    pub profile: String,
    pub size: u64,
    pub filename: Option<String>,
    /// The Hub's mark for the newest image of its family and profile. A Hub that does not send it
    /// marks nothing as old.
    #[serde(default = "newest")]
    pub latest: bool,
    #[serde(skip_serializing)]
    url: String,
    #[serde(skip_serializing)]
    sha256: String,
}

impl HubImage {
    /// The checksum the Hub lists for the download.
    pub fn sha256(&self) -> &str {
        &self.sha256
    }
}

fn newest() -> bool {
    true
}

#[derive(Deserialize)]
struct Catalogue {
    images: Vec<HubImage>,
}

/// A verified catalogue entry and a short-lived storage link. Keep the signed URL in Rust.
pub struct HubImageDownload {
    image: HubImage,
    location: Uri,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HubImageStep {
    Download,
    Import,
}

pub fn list_hub_images(hub: &str, session: &HubSession) -> Result<Vec<HubImage>, Error> {
    let answer = hub_get(hub, session, "/api/v1/images")?;
    match answer.status() {
        StatusCode::OK => {}
        StatusCode::NOT_FOUND | StatusCode::SERVICE_UNAVAILABLE => {
            return Err(Error::Hub("The Hub image catalogue is unavailable.".into()));
        }
        status => return Err(hub_status(status, "download Keeper OS images")),
    }
    let unreadable = || Error::Hub("The Hub returned an invalid image catalogue.".into());
    let mut bytes = Vec::new();
    answer
        .into_body()
        .into_reader()
        .take(MAX_CATALOGUE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| unreadable())?;
    if bytes.len() as u64 > MAX_CATALOGUE_BYTES {
        return Err(unreadable());
    }
    let catalogue: Catalogue = serde_json::from_slice(&bytes).map_err(|_| unreadable())?;
    if catalogue.images.len() > MAX_IMAGES {
        return Err(unreadable());
    }
    let mut seen = HashSet::new();
    for item in &catalogue.images {
        if !valid_image(item) || !seen.insert(&item.id) {
            return Err(unreadable());
        }
    }
    Ok(catalogue.images)
}

fn valid_image(image: &HubImage) -> bool {
    let id = &image.id;
    (1..=64).contains(&id.len())
        && !matches!(id.as_str(), "." | "..")
        && id.bytes().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'.' | b'_')
        })
        && image.url == format!("/download/image/{id}")
        && (1..=MAX_ARCHIVE_BYTES).contains(&image.size)
        && image.sha256.len() == 64
        && image.sha256.bytes().all(|b| b.is_ascii_hexdigit())
}

pub fn prepare_hub_image_download(
    hub: &str,
    session: &HubSession,
    id: &str,
) -> Result<HubImageDownload, Error> {
    // Use a fresh catalogue so the WebView never supplies a URL, size or checksum.
    let image = list_hub_images(hub, session)?
        .into_iter()
        .find(|image| image.id == id)
        .ok_or_else(|| Error::Hub("The selected image is no longer listed by the Hub.".into()))?;
    let answer = hub_get(hub, session, &image.url)?;
    if answer.status() != StatusCode::FOUND {
        return Err(hub_status(answer.status(), "download Keeper OS images"));
    }
    let invalid = || Error::Hub("The Hub returned an invalid image download link.".into());
    let location = answer
        .headers()
        .get(LOCATION)
        .and_then(|value| value.to_str().ok())
        .filter(|url| !url.contains('#'))
        .and_then(|url| url.parse::<Uri>().ok())
        .filter(|url| valid_download_location(hub, url))
        .ok_or_else(invalid)?;
    Ok(HubImageDownload { image, location })
}

pub(crate) fn valid_download_location(hub: &str, location: &Uri) -> bool {
    let Some(authority) = location.authority() else {
        return false;
    };
    if authority.host().is_empty() || authority.as_str().contains('@') {
        return false;
    }
    // Local developer Hubs can use a second loopback server to exercise the handoff.
    location.scheme_str() == Some("https")
        || (hub.starts_with("http://")
            && location.scheme_str() == Some("http")
            && matches!(authority.host(), "127.0.0.1" | "localhost"))
}

pub(crate) fn hub_get(
    hub: &str,
    session: &HubSession,
    path: &str,
) -> Result<Response<ureq::Body>, Error> {
    let hub = checked_base(hub)?;
    let bearer = session.authorization()?;
    agent()
        .get(format!("{hub}{path}"))
        .header(AUTHORIZATION, bearer)
        .header(ACCEPT_ENCODING, "identity")
        .call()
        .map_err(|_| Error::Hub("The Hub could not be reached.".into()))
}

/// The error for a status other than the expected one. `action` finishes "This account is not
/// permitted to ...".
pub(crate) fn hub_status(status: StatusCode, action: &str) -> Error {
    let message = match status {
        StatusCode::UNAUTHORIZED => {
            return Error::SignedOut("Please sign in to the Hub again.".into());
        }
        StatusCode::FORBIDDEN => format!("This account is not permitted to {action}."),
        _ => format!("The Hub request returned HTTP {}.", status.as_u16()),
    };
    Error::Hub(message)
}

/// Streams the archive into a temporary file and reuses the checked archive importer. The output
/// is published only after verification and expansion succeed. Setting `cancel` stops either step
/// with a cancelled error and leaves nothing behind.
pub fn download_hub_image(
    download: HubImageDownload,
    out: &Path,
    cancel: &AtomicBool,
    mut progress: impl FnMut(HubImageStep, u64, u64),
) -> Result<(), Error> {
    let HubImageDownload { image, location } = download;
    if out.exists() {
        return Err(ck_base_image::Error::Exists(out.display().to_string()).into());
    }
    let mut archive = NamedTempFile::new_in(folder_of(out))
        .map_err(|error| Error::io("creating a temporary Keeper OS download", error))?;
    download_archive(
        &location,
        image.size,
        part_size(image.size),
        &mut archive,
        cancel,
        |done, total| {
            progress(HubImageStep::Download, done, total);
        },
    )?;
    import_image_cancellable(archive.path(), out, &image.sha256, cancel, |done, total| {
        progress(HubImageStep::Import, done, total);
    })?;
    Ok(())
}

fn download_archive(
    location: &Uri,
    size: u64,
    part: u64,
    archive: &mut NamedTempFile,
    cancel: &AtomicBool,
    mut progress: impl FnMut(u64, u64),
) -> Result<(), Error> {
    // The download can be several GiB even though requesting its short-lived link is quick.
    let storage: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(Duration::from_secs(60)))
        // The per-read limit starts again at each read, so headers sent slowly need their own.
        .timeout_recv_response(Some(Duration::from_secs(60)))
        .timeout_global(Some(Duration::from_hours(4)))
        .build()
        .into();
    let cancelled = || cancel.load(Ordering::Relaxed);
    if cancelled() {
        return Err(ck_base_image::Error::Cancelled.into());
    }
    let first_range = (size > part).then_some((0, part));
    let first = storage_get(&storage, location, first_range)?;
    let mut done = 0;
    progress(done, size);
    // Storage that ignores the range answers 200 with the whole file, which one connection reads.
    if first_range.is_none() || first.status() == StatusCode::OK {
        check_part(&first, StatusCode::OK, size)?;
        return copy_part(first, size, archive, &cancelled, |count| {
            done += count;
            progress(done, size);
        });
    }
    check_part(&first, StatusCode::PARTIAL_CONTENT, part)?;
    download_parts(
        &storage,
        location,
        first,
        size,
        part,
        archive,
        cancel,
        |count| {
            done += count;
            progress(done, size);
        },
    )?;
    if cancelled() {
        return Err(ck_base_image::Error::Cancelled.into());
    }
    if done != size {
        return Err(wrong_size());
    }
    Ok(())
}

/// Fetches the file in parts of `part` bytes over several connections, each writing at its own
/// place in `archive`. `first` is the answer already got for part 0.
#[allow(clippy::too_many_arguments)]
fn download_parts(
    storage: &ureq::Agent,
    location: &Uri,
    first: Response<ureq::Body>,
    size: u64,
    part: u64,
    archive: &NamedTempFile,
    cancel: &AtomicBool,
    wrote: impl FnMut(u64),
) -> Result<(), Error> {
    let parts = size.div_ceil(part);
    let mut files = Vec::new();
    for _ in 0..parts.min(CONNECTIONS) {
        files.push(
            archive
                .reopen()
                .map_err(|error| Error::io("saving the Keeper OS download", error))?,
        );
    }
    // Part 0 is already being answered. With `part_size` every other part is asked for at once, one
    // to a connection; more parts than connections wait for a free one.
    let next = AtomicU64::new(1);
    let failed = AtomicBool::new(false);
    let (sender, written) = mpsc::channel();
    let mut first = Some(first);
    thread::scope(|scope| {
        let workers: Vec<_> = files
            .into_iter()
            .map(|mut file| {
                let mut answered = first.take();
                let sender = sender.clone();
                let (next, failed) = (&next, &failed);
                scope.spawn(move || {
                    let stopped =
                        || cancel.load(Ordering::Relaxed) || failed.load(Ordering::Relaxed);
                    let mut fetch = || -> Result<(), Error> {
                        loop {
                            let (index, response) = if let Some(response) = answered.take() {
                                (0, response)
                            } else {
                                let index = next.fetch_add(1, Ordering::Relaxed);
                                if index >= parts || stopped() {
                                    return Ok(());
                                }
                                let start = index * part;
                                let length = part.min(size - start);
                                let response =
                                    storage_get(storage, location, Some((start, length)))?;
                                check_part(&response, StatusCode::PARTIAL_CONTENT, length)?;
                                (index, response)
                            };
                            let start = index * part;
                            file.seek(SeekFrom::Start(start)).map_err(|error| {
                                Error::io("saving the Keeper OS download", error)
                            })?;
                            copy_part(
                                response,
                                part.min(size - start),
                                &mut file,
                                &stopped,
                                |n| {
                                    // The receiver lives until every worker is gone.
                                    let _ = sender.send(n);
                                },
                            )?;
                        }
                    };
                    let result = fetch();
                    // A worker stopped because of another one's failure has nothing to report.
                    result
                        .err()
                        .filter(|_| !failed.swap(true, Ordering::Relaxed))
                        .map_or(Ok(()), Err)
                })
            })
            .collect();
        drop(sender);
        written.into_iter().for_each(wrote);
        workers
            .into_iter()
            .try_for_each(|worker| worker.join().expect("a download thread panicked"))
    })
}

/// Asks storage for the file, or for `(start, length)` of it.
fn storage_get(
    storage: &ureq::Agent,
    location: &Uri,
    range: Option<(u64, u64)>,
) -> Result<Response<ureq::Body>, Error> {
    let mut request = storage.get(location).header(ACCEPT_ENCODING, "identity");
    if let Some((start, length)) = range {
        request = request.header(RANGE, format!("bytes={start}-{}", start + length - 1));
    }
    request
        .call()
        .map_err(|_| Error::Hub("The Keeper OS download storage could not be reached.".into()))
}

fn check_part(
    response: &Response<ureq::Body>,
    expected: StatusCode,
    length: u64,
) -> Result<(), Error> {
    if response.status() != expected {
        return Err(Error::Hub(format!(
            "The Keeper OS download storage returned HTTP {}. Please try downloading again.",
            response.status().as_u16()
        )));
    }
    if response
        .headers()
        .get(CONTENT_ENCODING)
        .is_some_and(|encoding| encoding != "identity")
    {
        return Err(Error::Hub(
            "The Keeper OS download used an unexpected encoding.".into(),
        ));
    }
    if response
        .body()
        .content_length()
        .is_some_and(|actual| actual != length)
    {
        return Err(wrong_size());
    }
    Ok(())
}

fn wrong_size() -> Error {
    Error::Hub("The Keeper OS download does not match its listed size.".into())
}

/// Writes the `length` bytes of one answer to `file`, where its cursor stands.
fn copy_part(
    response: Response<ureq::Body>,
    length: u64,
    file: &mut impl Write,
    stopped: &impl Fn() -> bool,
    mut wrote: impl FnMut(u64),
) -> Result<(), Error> {
    let mut reader = response.into_body().into_reader().take(length + 1);
    let mut buffer = vec![0; 1024 * 1024];
    let mut done = 0;
    loop {
        if stopped() {
            return Err(ck_base_image::Error::Cancelled.into());
        }
        let count = reader
            .read(&mut buffer)
            .map_err(|_| Error::Hub("The Keeper OS download was interrupted.".into()))?;
        if count == 0 {
            break;
        }
        done += count as u64;
        if done > length {
            return Err(wrong_size());
        }
        file.write_all(&buffer[..count])
            .map_err(|error| Error::io("saving the Keeper OS download", error))?;
        wrote(count as u64);
    }
    if done != length {
        return Err(wrong_size());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    use super::*;

    const DATA: &[u8] = b"abcdefghijklmnopqrstuvw";

    /// Storage that serves `DATA`, honouring a `Range` header only when `ranges` is set.
    fn storage(ranges: bool) -> Uri {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        let address = listener.local_addr().expect("address");
        thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.expect("connection");
                thread::spawn(move || {
                    let mut asked = None;
                    let mut lines = BufReader::new(&stream).lines();
                    while let Some(Ok(line)) = lines.next() {
                        if line.is_empty() {
                            break;
                        }
                        if let Some(range) = line.to_ascii_lowercase().strip_prefix("range: bytes=")
                        {
                            let (from, to) = range.split_once('-').expect("range");
                            let from: usize = from.parse().expect("start");
                            let to: usize = to.parse().expect("end");
                            asked = Some(from..to + 1);
                        }
                    }
                    let (status, body) = match asked.filter(|_| ranges) {
                        Some(range) => ("206 Partial Content", &DATA[range]),
                        None => ("200 OK", DATA),
                    };
                    let head = format!(
                        "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    // The client may hang up early.
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(body);
                });
            }
        });
        format!("http://{address}/image").parse().expect("address")
    }

    #[test]
    fn no_file_needs_more_requests_than_there_are_connections() {
        for size in [1, MIN_PART_BYTES * CONNECTIONS + 1, MAX_ARCHIVE_BYTES] {
            assert!(size.div_ceil(part_size(size)) <= CONNECTIONS, "{size}");
        }
    }

    #[test]
    fn parts_are_put_back_in_order_and_storage_without_ranges_still_works() {
        for ranges in [true, false] {
            let mut archive = NamedTempFile::new().expect("file");
            let mut last = 0;
            download_archive(
                &storage(ranges),
                DATA.len() as u64,
                2,
                &mut archive,
                &AtomicBool::new(false),
                |done, _| last = done,
            )
            .expect("download");
            assert_eq!(std::fs::read(archive.path()).expect("saved"), DATA);
            assert_eq!(last, DATA.len() as u64);
        }
    }
}
