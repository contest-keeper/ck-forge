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

/// No official image is larger, so a mirror cannot fill the disk before the checksum is compared.
const MAX_IMAGE_BYTES: u64 = 16 * 1024 * 1024 * 1024;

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
            "The download server is not responding (error {code}). Please try again in a few minutes."
        ),
        ureq::Error::StatusCode(code) => {
            format!("The download server refused the request (error {code}).")
        }
        other if transient(other) => {
            "The download server could not be reached. Please check your internet connection and try again."
                .to_string()
        }
        other => other.to_string(),
    }
}

/// One try at the whole transfer. `Retry` is a failure worth another go, `Stop` is not.
enum Attempt {
    Retry(String),
    Stop(Error),
}

/// Streams `url` into a fresh `part` file and returns its SHA-256. A fresh file and hash on every
/// try, so a body cut off half way never leaves bytes from the failed try behind.
fn stream(
    url: &str,
    part: &Path,
    limit: u64,
    progress: &mut impl FnMut(u64, u64),
) -> Result<String, Attempt> {
    let response = match agent(READ_TIMEOUT).get(url).call() {
        Ok(response) => response,
        Err(error) if transient(&error) => return Err(Attempt::Retry(friendly(&error))),
        Err(error) => {
            return Err(Attempt::Stop(Error::Download {
                url: url.to_owned(),
                detail: friendly(&error),
            }));
        }
    };
    let total = response.body().content_length().unwrap_or(0);
    let mut reader = response.into_body().into_reader();
    let mut file = File::create(part)
        .map_err(|e| Attempt::Stop(Error::io("creating the download file", e)))?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 20];
    let mut done = 0u64;
    loop {
        let count = reader.read(&mut buffer).map_err(|_| {
            Attempt::Retry(
                "The download was interrupted. Please check your internet connection and try again."
                    .to_owned(),
            )
        })?;
        if count == 0 {
            return Ok(hex(&hash.finalize()));
        }
        done += count as u64;
        if done > limit {
            return Err(Attempt::Stop(Error::Download {
                url: url.to_owned(),
                detail: "The download is larger than any image should be.".to_owned(),
            }));
        }
        hash.update(&buffer[..count]);
        file.write_all(&buffer[..count])
            .map_err(|e| Attempt::Stop(Error::io("writing the download", e)))?;
        progress(done, total);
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

    let part = target.with_extension("part");
    let mut attempt = 1;
    let actual = loop {
        match stream(&entry.url, &part, MAX_IMAGE_BYTES, &mut progress) {
            Ok(actual) => break actual,
            Err(Attempt::Retry(_)) if attempt < ATTEMPTS => {
                std::thread::sleep(Duration::from_secs(u64::from(attempt) * 3));
                attempt += 1;
            }
            Err(Attempt::Retry(detail)) => {
                let _ = fs::remove_file(&part);
                return Err(Error::Download {
                    url: entry.url.clone(),
                    detail,
                });
            }
            Err(Attempt::Stop(error)) => {
                let _ = fs::remove_file(&part);
                return Err(error);
            }
        }
    };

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
        assert!(text.contains("not responding") && !text.contains("http status"));
    }

    #[test]
    fn a_body_larger_than_the_limit_is_refused_and_not_retried() {
        use std::io::Write as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
        let url = format!("http://{}/image", listener.local_addr().expect("address"));
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("connection");
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            let head = "HTTP/1.1 200 OK
Content-Length: 100

";
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&[7u8; 100]);
        });
        let part = std::env::temp_dir().join(format!("ck-dl-limit-{}.part", std::process::id()));
        let result = stream(&url, &part, 50, &mut |_, _| {});
        // The limit is checked before a chunk is written, not after, and the file was started.
        let written = fs::metadata(&part)
            .expect("the download file was created")
            .len();
        let _ = fs::remove_file(&part);
        assert!(written <= 50, "{written} bytes were written");
        match result {
            Err(Attempt::Stop(Error::Download { detail, .. })) => {
                assert!(detail.contains("larger than any image"), "{detail}");
            }
            _ => panic!("the oversized body was not refused for its size"),
        }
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

    #[test]
    fn a_body_cut_off_half_way_is_fetched_again_from_the_start() {
        use std::io::Write as _;
        let body = b"0123456789";
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("port");
        let url = format!("http://{}/image", listener.local_addr().expect("address"));
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().take(2).enumerate() {
                let mut stream = stream.expect("connection");
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request);
                let head = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", body.len());
                let _ = stream.write_all(head.as_bytes());
                // The first try stops after four bytes.
                let sent = if n == 0 { &body[..4] } else { &body[..] };
                let _ = stream.write_all(sent);
            }
        });
        let dir = std::env::temp_dir().join(format!("ck-dl-{}", std::process::id()));
        let entry = Entry {
            id: "t".to_owned(),
            label: String::new(),
            url,
            sha256: hex(&Sha256::digest(body)),
            disk_gb: 1,
            provision: String::new(),
        };
        let path = fetch(&entry, &dir, |_, _| {}).expect("second try completes");
        assert_eq!(fs::read(&path).expect("image"), body);
        let _ = fs::remove_dir_all(&dir);
    }
}
