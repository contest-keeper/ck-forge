//! Fetches the official image and checks it against the catalog.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::{Entry, Error};

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

pub fn sha256_file(path: &Path) -> Result<String, Error> {
    let mut file =
        File::open(path).map_err(|e| Error::io(format!("opening {}", path.display()), e))?;
    sha256_reader(&mut file).map_err(|e| Error::io(format!("reading {}", path.display()), e))
}

pub(crate) fn sha256_reader(file: &mut impl Read) -> std::io::Result<String> {
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    loop {
        let count = file.read(&mut buffer)?;
        if count == 0 {
            return Ok(hex(&hash.finalize()));
        }
        hash.update(&buffer[..count]);
    }
}

/// A download that sends nothing for this long has stalled.
const READ_TIMEOUT: Duration = Duration::from_secs(60);

fn agent(read: Duration) -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_connect(Some(Duration::from_secs(30)))
        .timeout_per_read(Some(read))
        .build()
        .into()
}

const ATTEMPTS: u32 = 3;

/// A mirror that answers 5xx or drops the connection is usually back within seconds, so these are
/// tried again; a 4xx is a real refusal and is not.
fn transient(error: &ureq::Error) -> bool {
    match error {
        ureq::Error::StatusCode(code) => *code >= 500,
        ureq::Error::Io(_) | ureq::Error::Timeout(_) | ureq::Error::ConnectionFailed => true,
        _ => false,
    }
}

/// What the admin reads: no raw "http status" and no long address.
fn friendly(error: &ureq::Error) -> String {
    match error {
        ureq::Error::StatusCode(code) if *code >= 500 => format!(
            "the download server is not answering (error {code}). Try again in a few minutes"
        ),
        ureq::Error::StatusCode(code) => {
            format!("the download server refused the request (error {code})")
        }
        other if transient(other) => {
            "the download server could not be reached. Check the internet connection and try again"
                .to_string()
        }
        other => other.to_string(),
    }
}

fn get_with_retry(url: &str) -> Result<ureq::http::Response<ureq::Body>, String> {
    let mut attempt = 1;
    loop {
        match agent(READ_TIMEOUT).get(url).call() {
            Ok(response) => return Ok(response),
            Err(error) if transient(&error) && attempt < ATTEMPTS => {
                std::thread::sleep(Duration::from_secs(u64::from(attempt) * 3));
                attempt += 1;
            }
            Err(error) => return Err(friendly(&error)),
        }
    }
}

/// Returns the downloaded image in `cache`, fetching it when it is not there yet. A cached file
/// is checked again, so a damaged cache is replaced. `progress` gets the bytes done and the total.
pub fn fetch(
    entry: &Entry,
    cache: &Path,
    mut progress: impl FnMut(u64, u64),
) -> Result<PathBuf, Error> {
    fs::create_dir_all(cache).map_err(|e| Error::io("creating the cache folder", e))?;
    let target = cache.join(format!("{}-{}.qcow2", entry.id, &entry.sha256[..12]));
    if target.exists() && sha256_file(&target)? == entry.sha256 {
        return Ok(target);
    }

    let download_error = |detail: String| Error::Download {
        url: entry.url.clone(),
        detail,
    };
    let response = get_with_retry(&entry.url).map_err(download_error)?;
    let total = response.body().content_length().unwrap_or(0);
    let mut reader = response.into_body().into_reader();

    let part = target.with_extension("part");
    let mut file = File::create(&part).map_err(|e| Error::io("creating the download file", e))?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    let mut done = 0u64;
    loop {
        let count = reader
            .read(&mut buffer)
            .map_err(|e| download_error(e.to_string()))?;
        if count == 0 {
            break;
        }
        hash.update(&buffer[..count]);
        file.write_all(&buffer[..count])
            .map_err(|e| Error::io("writing the download", e))?;
        done += count as u64;
        progress(done, total);
    }
    drop(file);

    let actual = hex(&hash.finalize());
    if actual != entry.sha256 {
        let _ = fs::remove_file(&part);
        return Err(Error::Checksum {
            expected: entry.sha256.clone(),
            actual,
        });
    }
    fs::rename(&part, &target).map_err(|e| Error::io("finishing the download", e))?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_errors_are_retried_and_worded_plainly() {
        assert!(transient(&ureq::Error::StatusCode(503)));
        assert!(!transient(&ureq::Error::StatusCode(404)));
        let text = friendly(&ureq::Error::StatusCode(503));
        assert!(text.contains("not answering") && !text.contains("http status"));
    }

    #[test]
    fn a_server_that_never_answers_ends_the_request() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
        let url = format!("http://{}/image", listener.local_addr().expect("address"));
        let (done, result) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _ = done.send(agent(Duration::from_millis(300)).get(&url).call().is_err());
        });
        // The listener accepts into its backlog and never replies.
        assert_eq!(result.recv_timeout(Duration::from_secs(10)), Ok(true));
        drop(listener);
    }
}
