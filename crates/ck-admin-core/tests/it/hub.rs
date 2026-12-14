use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use ck_admin_core::{Error, push_registry};
use tempfile::TempDir;

/// Answers one request per canned reply, and hands back what it was sent.
fn fake_hub<T: AsRef<[u8]> + Send + 'static>(
    replies: Vec<T>,
) -> (String, thread::JoinHandle<Vec<String>>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = format!("http://{}", listener.local_addr().expect("address"));
    let handle = thread::spawn(move || {
        let mut seen = Vec::new();
        for reply in replies {
            let (mut stream, _) = listener.accept().expect("accept");
            let mut buffer = vec![0_u8; 65536];
            let mut got = 0;
            // Read until the whole request (headers and body) has arrived.
            loop {
                got += stream.read(&mut buffer[got..]).expect("read");
                let text = String::from_utf8_lossy(&buffer[..got]).into_owned();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix("content-length: ")
                                .map(str::to_owned)
                        })
                        .and_then(|n| n.trim().parse::<usize>().ok())
                        .unwrap_or(0);
                    if body.len() >= length {
                        seen.push(text);
                        break;
                    }
                }
            }
            stream.write_all(reply.as_ref()).expect("reply");
        }
        seen
    });
    (address, handle)
}

fn reply(status: &str, headers: &str, body: &str) -> String {
    format!(
        "HTTP/1.1 {status}\r\n{headers}content-length: {}\r\ncontent-type: application/json\r\nconnection: close\r\n\r\n{body}",
        body.len()
    )
}

/// The Hub's answer about an account that belongs to one organization, `acm`.
fn start_reply() -> String {
    reply(
        "200 OK",
        "",
        r#"{"code":"K7QM-42XP","poll_key":"secret-poll-key","expires_in":600}"#,
    )
}

fn approved(token: &str, email: &str) -> String {
    reply(
        "200 OK",
        "",
        &format!(r#"{{"status":"approved","token":"{token}","email":"{email}"}}"#),
    )
}

/// A session got the way Forge gets it: a pairing the fake Hub approves at once.
fn paired(hub: &str) -> ck_admin_core::HubSession {
    let pairing = ck_admin_core::start_pairing(hub).expect("pairing");
    ck_admin_core::wait_for_pairing(
        hub,
        &pairing,
        std::time::Duration::from_secs(5),
        std::time::Duration::from_millis(10),
    )
    .expect("session")
}

fn me() -> String {
    reply("200 OK", "", r#"{"organizations":[{"slug":"acm"}]}"#)
}

mod contest_docs {
    use std::sync::atomic::AtomicBool;

    use super::{fake_hub, me, reply};
    use ck_admin_core::{Error, HubSession, Profile, StickDocs};
    use serde_json::json;
    use tempfile::TempDir;

    const ROOT: &str = "/api/v1/orgs/acm/contests/Cup%20Final/docs";
    const TEXT: &str = "Contest notes";

    fn profile() -> Profile {
        let mut profile = Profile::template();
        profile.settings.contest.name = "Cup Final".into();
        profile
    }

    fn picks(sha256: &str) -> String {
        reply(
            "200 OK",
            "",
            &json!({"packages": [{
                "id": "notes", "name": "Notes", "filename": "notes.txt", "kind": "text",
                "url": format!("{ROOT}/notes"), "size": TEXT.len(), "sha256": sha256
            }]})
            .to_string(),
        )
    }

    fn session() -> HubSession {
        HubSession::restore("fixture-bearer".to_owned(), "admin@example.test".to_owned())
    }

    #[test]
    fn standalone_document_is_wrapped_and_only_the_hub_receives_credentials() {
        let dir = TempDir::new().expect("temp directory");
        let image = crate::support::make_image_with_config_size(&dir, "docs.img", 576);
        ck_image::write_config_file(&image, "ck-docs-v1", b"1\n").expect("marker");
        let (storage, storage_seen) = fake_hub(vec![reply("200 OK", "", TEXT)]);
        let (hub, hub_seen) = fake_hub(vec![
            me(),
            picks(&ck_crypto::sha256_hex(TEXT.as_bytes())),
            reply(
                "302 Found",
                &format!("location: {storage}/notes?sig=fixture\r\n"),
                "",
            ),
        ]);
        let mut profile = profile();
        profile.name = "Cup Final".into();
        profile.settings.contest.name.clear();
        // A cache file nobody has used for months goes; the image next to it is new and stays.
        let stale = dir.path().join("a".repeat(64));
        std::fs::write(&stale, b"old").expect("stale file");
        std::fs::File::options()
            .write(true)
            .open(&stale)
            .and_then(|file| {
                file.set_modified(
                    std::time::SystemTime::now() - std::time::Duration::from_hours(1440),
                )
            })
            .expect("old mtime");
        let mut reports = Vec::new();
        let docs = StickDocs::prepare(
            &hub,
            &session(),
            &mut profile,
            &image,
            0,
            dir.path(),
            &AtomicBool::new(false),
            false,
            &mut |done, total| reports.push((done, total)),
        )
        .expect("prepare notes");
        let size = TEXT.len() as u64;
        assert_eq!(reports.last(), Some(&(size, size)));
        assert!(reports.iter().all(|&(done, total)| done <= total));
        assert!(!stale.exists() && image.exists());
        docs.write_to(&image, &AtomicBool::new(false))
            .expect("write selected documents");
        let entries = &profile.settings.files;
        let [file] = entries.as_slice() else {
            panic!("expected exactly one file")
        };
        let bytes = ck_image::read_config_file(&image, "file-1").expect("stored archive");
        assert_eq!(file.name, "docs-notes.tar.zst");
        assert!(ck_protocol::is_valid_stick_file_name(&file.name));
        assert_eq!(profile.settings.docs[0].file, file.name);
        assert_eq!(file.target, ck_protocol::FileTarget::Docs);
        assert_eq!(file.size, docs.total_bytes());
        assert_eq!(file.size, bytes.len() as u64);
        assert_eq!(file.sha256, ck_crypto::sha256_hex(&bytes));
        assert_eq!(profile.settings.docs[0].sha256, file.sha256);
        let package = zstd::stream::decode_all(bytes.as_slice()).expect("zstd archive");
        let mut tar = tar::Archive::new(package.as_slice());
        let mut entries = tar.entries().expect("archive entries");
        let mut entry = entries.next().expect("one entry").expect("regular member");
        assert_eq!(
            entry.path().expect("file path"),
            std::path::Path::new("notes.txt")
        );
        let mut contents = String::new();
        std::io::Read::read_to_string(&mut entry, &mut contents).expect("notes");
        assert_eq!(contents, TEXT);
        assert!(entries.next().is_none());
        let requests = hub_seen.join().expect("Hub received requests");
        assert!(requests[1].starts_with(&format!("GET {ROOT} ")));
        assert!(
            requests[2]
                .to_lowercase()
                .contains("authorization: bearer fixture-bearer")
        );
        let requests = storage_seen.join().expect("storage received the download");
        assert!(!requests[0].to_lowercase().contains("authorization:"));
    }

    #[test]
    fn old_images_refuse_documents_before_requesting_the_download() {
        let dir = TempDir::new().expect("temp directory");
        let image = crate::support::make_image_with_config(&dir, "old.img");
        let (hub, seen) = fake_hub(vec![me(), picks(&ck_crypto::sha256_hex(TEXT.as_bytes()))]);
        let result = StickDocs::prepare(
            &hub,
            &session(),
            &mut profile(),
            &image,
            0,
            dir.path(),
            &AtomicBool::new(false),
            false,
            &mut |_, _| {},
        );
        assert!(
            result
                .err()
                .expect("unsupported image")
                .to_string()
                .contains("support")
        );
        assert_eq!(seen.join().expect("Hub requests").len(), 2);
    }

    fn cppreference_picks(size: u64, digest: &str) -> String {
        reply(
            "200 OK",
            "",
            &json!({"packages": [{
                "id": "cppreference-fixture", "name": "C and C++ reference",
                "filename": "cppreference-fixture.tar.zst", "kind": "tar_zst",
                "url": format!("{ROOT}/cppreference-fixture"), "size": size, "sha256": digest
            }]})
            .to_string(),
        )
    }

    #[test]
    fn curated_cppreference_is_copied_exactly_and_reused_from_the_checked_cache() {
        let dir = TempDir::new().expect("temp directory");
        let image = crate::support::make_image_with_config_size(&dir, "docs.img", 576);
        ck_image::write_config_file(&image, "ck-docs-v1", b"1\n").expect("marker");
        let contents = b"<html><h1>C and C++ reference fixture</h1></html>";
        let mut tar = tar::Builder::new(Vec::new());
        let mut header = tar::Header::new_gnu();
        header.set_mode(0o644);
        header.set_size(contents.len() as u64);
        tar.append_data(&mut header, "index.html", contents.as_slice())
            .expect("fixture entry");
        let tar = tar.into_inner().expect("finish tar");
        let archive = zstd::stream::encode_all(tar.as_slice(), 1).expect("fixture zstd");
        let pick = cppreference_picks(archive.len() as u64, &ck_crypto::sha256_hex(&archive));
        let mut blob = format!(
            "HTTP/1.1 200 OK\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
            archive.len()
        )
        .into_bytes();
        blob.extend_from_slice(&archive);
        let (hub, seen) = fake_hub(vec![me().into_bytes(), pick.clone().into_bytes(), blob]);
        // A corrupt entry at the digest path must be replaced by the verified download.
        let cached = dir.path().join(ck_crypto::sha256_hex(&archive));
        std::fs::write(&cached, b"corrupt").expect("corrupt cache entry");
        let mut first = profile();
        let docs = StickDocs::prepare(
            &hub,
            &session(),
            &mut first,
            &image,
            0,
            dir.path(),
            &AtomicBool::new(false),
            false,
            &mut |_, _| {},
        )
        .expect("prepare cppreference");
        assert_eq!(std::fs::read(&cached).expect("repaired cache"), archive);
        assert_eq!(docs.total_bytes(), archive.len() as u64);
        docs.write_to(&image, &AtomicBool::new(false))
            .expect("write fixture");
        assert_eq!(
            ck_image::read_config_file(&image, "file-1").expect("written archive"),
            archive
        );
        assert_eq!(seen.join().expect("Hub requests").len(), 3);
        // A cancel stops the copy, and a cache file swapped after preflight is never written.
        assert!(docs.write_to(&image, &AtomicBool::new(true)).is_err());
        std::fs::write(&cached, vec![b'x'; archive.len()]).expect("swap the cache entry");
        assert!(matches!(
            docs.write_to(&image, &AtomicBool::new(false)),
            Err(Error::Files(_))
        ));
        std::fs::write(&cached, &archive).expect("restore the cache entry");

        let (hub, seen) = fake_hub(vec![me(), pick]);
        let mut second = profile();
        StickDocs::prepare(
            &hub,
            &session(),
            &mut second,
            &image,
            0,
            dir.path(),
            &AtomicBool::new(false),
            false,
            &mut |_, _| {},
        )
        .expect("use the cache");
        assert_eq!(second.settings.docs, first.settings.docs);
        assert_eq!(seen.join().expect("only Hub list requests").len(), 2);
    }

    #[test]
    fn insufficient_document_space_is_refused_before_downloading() {
        let dir = TempDir::new().expect("temp directory");
        let image = crate::support::make_image_with_config_size(&dir, "docs.img", 576);
        ck_image::write_config_file(&image, "ck-docs-v1", b"1\n").expect("marker");
        let (hub, seen) = fake_hub(vec![
            me(),
            cppreference_picks(10 * 1024 * 1024, &"1".repeat(64)),
        ]);
        let mut profile = profile();
        let result = StickDocs::prepare(
            &hub,
            &session(),
            &mut profile,
            &image,
            570 * 1024 * 1024,
            dir.path(),
            &AtomicBool::new(false),
            false,
            &mut |_, _| {},
        );
        assert!(
            result
                .err()
                .expect("insufficient room")
                .to_string()
                .contains("room")
        );
        assert_eq!(profile.settings.docs, Vec::<ck_protocol::DocPackage>::new());
        assert_eq!(seen.join().expect("only Hub list requests").len(), 2);
    }

    #[test]
    fn a_pick_whose_url_leaves_the_contest_path_is_refused_without_a_download() {
        let dir = TempDir::new().expect("temp directory");
        let image = crate::support::make_image_with_config_size(&dir, "docs.img", 576);
        ck_image::write_config_file(&image, "ck-docs-v1", b"1\n").expect("marker");
        let other = reply(
            "200 OK",
            "",
            &json!({"packages": [{
                "id": "notes", "name": "Notes", "filename": "notes.txt", "kind": "text",
                "url": "/api/v1/orgs/other/contests/Cup%20Final/docs/notes",
                "size": TEXT.len(), "sha256": "1".repeat(64)
            }]})
            .to_string(),
        );
        let (hub, seen) = fake_hub(vec![me(), other]);
        let mut profile = profile();
        let result = StickDocs::prepare(
            &hub,
            &session(),
            &mut profile,
            &image,
            0,
            dir.path(),
            &AtomicBool::new(false),
            false,
            &mut |_, _| {},
        );
        assert!(
            result
                .err()
                .expect("foreign url")
                .to_string()
                .contains("invalid list")
        );
        assert_eq!(profile.settings.docs, Vec::<ck_protocol::DocPackage>::new());
        assert_eq!(seen.join().expect("Hub requests").len(), 2);
    }

    #[test]
    fn a_file_from_this_computer_goes_to_the_org_library_with_the_session_in_the_header() {
        use ck_admin_core::upload_library_doc;
        let dir = TempDir::new().expect("temp directory");
        let notes = dir.path().join("notes.md");
        std::fs::write(&notes, "# Notes").expect("file");
        let langs = vec!["cpp".to_owned()];
        let (hub, seen) = fake_hub(vec![me(), reply("201 Created", "", "{}")]);
        upload_library_doc(&hub, &session(), &notes, " Notes ", &langs).expect("uploaded");
        let sent = seen.join().expect("hub").join("\n");
        assert!(
            sent.contains("POST /api/v1/orgs/acm/docs/file HTTP/1.1"),
            "{sent}"
        );
        assert!(sent.contains("Bearer fixture-bearer"));
        assert!(
            sent.contains(r#""title": "Notes""#) && sent.contains("IyBOb3Rlcw=="),
            "{sent}"
        );

        // An old Hub has no such route: a plain sentence, not a crash.
        let (hub, _seen) = fake_hub(vec![me(), reply("404 Not Found", "", "")]);
        let why = upload_library_doc(&hub, &session(), &notes, "Notes", &langs)
            .unwrap_err()
            .to_string();
        assert!(why.contains("needs an update"), "{why}");

        // Nothing is sent for a file or title the Hub would refuse (no fake Hub to answer).
        let exe = dir.path().join("run.exe");
        std::fs::write(&exe, "x").expect("file");
        let big = dir.path().join("big.txt");
        std::fs::write(&big, vec![b'a'; 8 * 1024 * 1024 + 1]).expect("file");
        for (path, title, languages) in [
            (&exe, "t", langs.clone()),
            (&big, "t", langs.clone()),
            (&notes, "", langs.clone()),
            (&notes, "t", vec!["rust".to_owned()]),
            (&dir.path().join("missing.md"), "t", langs.clone()),
        ] {
            let result =
                upload_library_doc("http://127.0.0.1:9", &session(), path, title, &languages);
            assert!(result.is_err());
        }
    }

    #[test]
    fn a_missing_document_list_stops_the_stick_unless_the_admin_accepted_it() {
        let dir = TempDir::new().expect("temp directory");
        let image = crate::support::make_image_with_config_size(&dir, "docs.img", 576);
        for (allow, ok) in [(false, false), (true, true)] {
            let (hub, _seen) = fake_hub(vec![me(), reply("404 Not Found", "", "")]);
            let mut profile = profile();
            let result = StickDocs::prepare(
                &hub,
                &session(),
                &mut profile,
                &image,
                0,
                dir.path(),
                &AtomicBool::new(false),
                allow,
                &mut |_, _| {},
            );
            assert_eq!(result.is_ok(), ok);
            if !ok {
                let why = result.err().expect("refused").to_string();
                assert!(why.contains("no document list") && why.contains("Cup Final"));
            }
            assert!(profile.settings.files.is_empty() && profile.settings.docs.is_empty());
        }
    }

    #[test]
    fn a_bad_document_digest_never_puts_an_archive_in_the_settings() {
        let dir = TempDir::new().expect("temp directory");
        let image = crate::support::make_image_with_config_size(&dir, "docs.img", 576);
        ck_image::write_config_file(&image, "ck-docs-v1", b"1\n").expect("marker");
        let (hub, seen) = fake_hub(vec![
            me(),
            picks(&"1".repeat(64)),
            reply("200 OK", "", TEXT),
        ]);
        let mut profile = profile();
        let result = StickDocs::prepare(
            &hub,
            &session(),
            &mut profile,
            &image,
            0,
            dir.path(),
            &AtomicBool::new(false),
            false,
            &mut |_, _| {},
        );
        assert!(
            result
                .err()
                .expect("wrong digest")
                .to_string()
                .contains("SHA-256")
        );
        assert!(profile.settings.files.is_empty() && profile.settings.docs.is_empty());
        assert!(!dir.path().join("1".repeat(64)).exists());
        assert_eq!(seen.join().expect("Hub requests").len(), 3);
    }
}

mod hub_images {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::{fake_hub, reply};
    use ck_admin_core::{
        HubImageStep, HubSession, download_hub_image, list_hub_images, prepare_hub_image_download,
    };
    use serde_json::json;
    use tempfile::TempDir;

    const PATH: &str = "/download/image/keeper-os-fixture";
    const ARCHIVE: &[u8] = b"\x28\xb5\x2f\xfd\x20\x03\x19\x00\x00abc";
    const BLOB_PATH: &str = "/fixture.img.zst?sig=fixture-signed-value";

    fn session() -> HubSession {
        HubSession::restore("fixture-bearer".to_owned(), "admin@example.test".to_owned())
    }

    fn catalogue(path: &str, size: usize, digest: &str) -> String {
        reply(
            "200 OK",
            "",
            &json!({"images": [{
                "id": "keeper-os-fixture", "name": "Keeper OS", "version": "1.0",
                "url": path, "size": size, "sha256": digest, "family": "ubuntu",
                "profile": "generic", "source_offer_url": null
            }]})
            .to_string(),
        )
    }

    fn archive_reply(status: &str, headers: &str) -> Vec<u8> {
        let mut bytes = format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n",
            ARCHIVE.len(),
        )
        .into_bytes();
        bytes.extend_from_slice(ARCHIVE);
        bytes
    }

    #[test]
    fn pulls_a_verified_image_without_forwarding_the_hub_session() {
        let (blob, blob_requests) = fake_hub(vec![archive_reply("200 OK", "")]);
        let location = format!("Location: {blob}{BLOB_PATH}\r\n");
        let list = catalogue(PATH, ARCHIVE.len(), &ck_crypto::sha256_hex(ARCHIVE));
        let (hub, hub_requests) =
            fake_hub(vec![list.clone(), list, reply("302 Found", &location, "")]);
        let items = list_hub_images(&hub, &session()).expect("catalogue");
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, "Keeper OS");
        assert_eq!(items[0].filename, None, "older catalogue without filename");

        let download =
            prepare_hub_image_download(&hub, &session(), &items[0].id).expect("location");
        let dir = TempDir::new().expect("dir");
        let out = dir.path().join("base.img");
        let mut stages = Vec::new();
        download_hub_image(
            download,
            &out,
            &AtomicBool::new(false),
            |step, done, total| {
                stages.push((step, done, total));
            },
        )
        .expect("verified image");
        assert_eq!(std::fs::read(&out).expect("raw image"), b"abc");
        assert_eq!(dir.path().read_dir().expect("files").count(), 1);
        assert!(stages.iter().any(|(step, done, total)| {
            *step == HubImageStep::Download && *done == *total && *total > 0
        }));
        assert!(stages.iter().any(|(step, done, total)| {
            *step == HubImageStep::Import && *done == *total && *total > 0
        }));
        let target = dir.path().join("written.img");
        let checked = ck_writer::write_image(&out, &target, |_, _, _| {}).expect("write test file");
        assert_eq!(checked, ck_crypto::sha256_hex(b"abc"));
        assert!(
            std::fs::read(target)
                .expect("written image")
                .starts_with(b"abc")
        );

        let seen = hub_requests.join().expect("hub requests");
        assert!(seen[2].starts_with(&format!("GET {PATH} HTTP/1.1")));
        for request in seen {
            assert!(
                request
                    .to_ascii_lowercase()
                    .contains("authorization: bearer fixture-bearer")
            );
        }
        let seen = blob_requests.join().expect("blob requests");
        assert!(seen[0].starts_with(&format!("GET {BLOB_PATH} HTTP/1.1")));
        assert!(!seen[0].to_ascii_lowercase().contains("authorization:"));
        assert!(!seen[0].to_ascii_lowercase().contains("cookie:"));
    }

    #[test]
    fn a_cancel_during_either_step_leaves_nothing_behind() {
        for at in [HubImageStep::Download, HubImageStep::Import] {
            let (blob, _) = fake_hub(vec![archive_reply("200 OK", "")]);
            let list = catalogue(PATH, ARCHIVE.len(), &ck_crypto::sha256_hex(ARCHIVE));
            let location = format!("Location: {blob}{BLOB_PATH}\r\n");
            let (hub, _) = fake_hub(vec![list, reply("302 Found", &location, "")]);
            let download = prepare_hub_image_download(&hub, &session(), "keeper-os-fixture")
                .expect("location");
            let dir = TempDir::new().expect("dir");
            let cancel = AtomicBool::new(false);
            let error = download_hub_image(
                download,
                &dir.path().join("base.img"),
                &cancel,
                |step, _, _| {
                    if step == at {
                        cancel.store(true, Ordering::Relaxed);
                    }
                },
            )
            .unwrap_err();
            assert_eq!(error.to_string(), "The download was cancelled.");
            assert_eq!(dir.path().read_dir().expect("files").count(), 0);
        }
    }

    #[test]
    fn rejects_unsafe_catalogue_paths_and_locations_without_disclosing_them() {
        let digest = ck_crypto::sha256_hex(ARCHIVE);
        let unsafe_path = "https://other.example.test/?sig=fixture-signed-value";
        let (hub, _) = fake_hub(vec![catalogue(unsafe_path, ARCHIVE.len(), &digest)]);
        let error = list_hub_images(&hub, &session()).unwrap_err();
        assert!(!error.to_string().contains("fixture-signed-value"));
        for location in [
            "http://outside.example.test/image?sig=fixture-signed-value",
            "https://name:password@outside.example.test/image?sig=fixture-signed-value",
            "/relative?sig=fixture-signed-value",
        ] {
            let (hub, _) = fake_hub(vec![
                catalogue(PATH, ARCHIVE.len(), &digest),
                reply("302 Found", &format!("Location: {location}\r\n"), ""),
            ]);
            let Err(error) = prepare_hub_image_download(&hub, &session(), "keeper-os-fixture")
            else {
                panic!("unsafe location accepted");
            };
            assert!(!error.to_string().contains("fixture-signed-value"));
        }
    }

    #[test]
    fn refuses_wrong_sizes_corrupt_archives_and_storage_redirects() {
        let digest = ck_crypto::sha256_hex(ARCHIVE);
        let corrupt_digest = "0".repeat(64);
        for (size, expected, status, headers) in [
            (ARCHIVE.len() - 1, digest.as_str(), "200 OK", ""),
            (ARCHIVE.len() + 1, digest.as_str(), "200 OK", ""),
            (ARCHIVE.len(), corrupt_digest.as_str(), "200 OK", ""),
            (
                ARCHIVE.len(),
                digest.as_str(),
                "302 Found",
                "Location: /elsewhere?sig=fixture-signed-value\r\n",
            ),
        ] {
            let (blob, _) = fake_hub(vec![archive_reply(status, headers)]);
            let (hub, _) = fake_hub(vec![
                catalogue(PATH, size, expected),
                reply("302 Found", &format!("Location: {blob}{BLOB_PATH}\r\n"), ""),
            ]);
            let download = prepare_hub_image_download(&hub, &session(), "keeper-os-fixture")
                .expect("location");
            let dir = TempDir::new().expect("dir");
            let out = dir.path().join("base.img");
            let error = download_hub_image(download, &out, &AtomicBool::new(false), |_, _, _| {})
                .unwrap_err();
            assert!(!error.to_string().contains("fixture-signed-value"));
            if status == "302 Found" {
                assert!(error.to_string().contains("storage returned HTTP 302"));
            }
            assert_eq!(dir.path().read_dir().expect("files").count(), 0);
        }
    }
}

mod enrolment {
    use ck_admin_core::{
        CredentialScope, Error, HardwareId, HubSession, fetch_data_recipient, mint_enrolment_code,
        push_registry_signed_in, record_config_hash, sign_settings,
    };
    use ck_protocol::{EnrolmentCode, EnrolmentConfig, Settings};
    use serde_json::{Value, json};
    use time::{OffsetDateTime, format_description::well_known::Rfc3339};

    use super::{fake_hub, me, reply};

    fn session() -> HubSession {
        HubSession::restore(
            "fixture-admin-session".to_owned(),
            "admin@example.test".to_owned(),
        )
    }

    fn utc(text: &str) -> OffsetDateTime {
        OffsetDateTime::parse(text, &Rfc3339).expect("UTC time")
    }

    #[test]
    fn asks_the_hub_to_sign_the_exact_bytes_of_the_settings() {
        let signature = "ck-settings-signature-v1 0123456789abcdef c2ln\n";
        let (hub, requests) = fake_hub(vec![
            me(),
            reply(
                "200 OK",
                "",
                &json!({"signature": signature, "key_id": "0123456789abcdef"}).to_string(),
            ),
        ]);
        let settings = b"{\"schema\": 3,\n  \"stick_id\": \"03c9f556\"}";
        let answer = sign_settings(&hub, &session(), settings).expect("signed");
        assert_eq!(answer, signature);
        let requests = requests.join().expect("Hub requests");
        assert!(requests[0].starts_with("GET /api/v1/me HTTP/1.1\r\n"));
        let (headers, body) = requests[1].split_once("\r\n\r\n").expect("HTTP request");
        assert!(headers.starts_with("POST /api/v1/orgs/acm/config-signatures HTTP/1.1\r\n"));
        assert!(
            headers
                .to_ascii_lowercase()
                .contains("authorization: bearer fixture-admin-session")
        );
        let sent: Value = serde_json::from_str(body).expect("request");
        let bytes = base64::Engine::decode(
            &base64::engine::general_purpose::STANDARD,
            sent["config"].as_str().expect("base64"),
        )
        .expect("base64");
        assert_eq!(
            bytes, settings,
            "the Hub gets exactly the bytes that will be written"
        );
    }

    #[test]
    fn the_org_recipient_goes_in_the_signed_bytes_only_when_configured() {
        let recipient = "age15feryxhrdz9m6y09mr8wrerwzgj6f8ntxvhxyrdlm5aahn0t09nl4ujy86";
        let config = EnrolmentConfig::new(
            ck_protocol::StickId::parse("12345678-1234-1234-1234-1234567890ab").expect("stick ID"),
            "2026-11-10T15:22".parse().expect("time"),
            Some(1),
            EnrolmentCode::parse("ABCD-EFGH-JKLM-NPQR-STUV").expect("code"),
            Settings::default(),
        );
        let legacy = serde_json::to_vec_pretty(&config).expect("legacy settings");
        for expected in [Some(recipient), None] {
            let (hub, requests) = fake_hub(vec![
                me(),
                reply(
                    "200 OK",
                    "",
                    &json!({"data_recipient": expected}).to_string(),
                ),
                reply("200 OK", "", r#"{"signature":"fixture-signature"}"#),
            ]);
            let session = session();
            let mut config = config.clone();
            config.settings.data_recipient =
                fetch_data_recipient(&hub, &session).expect("recipient lookup");
            let bytes = serde_json::to_vec_pretty(&config).expect("settings");
            sign_settings(&hub, &session, &bytes).expect("signed");
            let requests = requests.join().expect("Hub requests");
            assert!(requests[1].starts_with("GET /api/v1/orgs/acm/data-recipient HTTP/1.1\r\n"));
            assert!(
                requests[1]
                    .to_ascii_lowercase()
                    .contains("authorization: bearer fixture-admin-session")
            );
            let (_, body) = requests[2].split_once("\r\n\r\n").expect("HTTP request");
            let body: Value = serde_json::from_str(body).expect("request");
            let signed = base64::Engine::decode(
                &base64::engine::general_purpose::STANDARD,
                body["config"].as_str().expect("base64"),
            )
            .expect("signed settings bytes");
            if let Some(expected) = expected {
                let payload: Value = serde_json::from_slice(&signed).expect("signed settings");
                assert_eq!(payload["data_recipient"], expected);
            } else {
                assert_eq!(signed, legacy);
                assert!(!String::from_utf8_lossy(&signed).contains("data_recipient"));
            }
        }
    }

    #[test]
    fn an_unavailable_or_invalid_org_recipient_is_refused() {
        for (status, body) in [
            ("401 Unauthorized", "{}"),
            ("403 Forbidden", "{}"),
            ("404 Not Found", "{}"),
            ("503 Service Unavailable", "{}"),
            ("200 OK", "{"),
            ("200 OK", "{}"),
            ("200 OK", "null"),
            ("200 OK", "[null]"),
            ("200 OK", r#"{"data_recipient":64,"data_recipient":null}"#),
            ("200 OK", r#"{"data_recipient":64}"#),
            ("200 OK", r#"{"data_recipient":"invalid-recipient"}"#),
        ] {
            let (hub, requests) = fake_hub(vec![me(), reply(status, "", body)]);
            let error = fetch_data_recipient(&hub, &session()).expect_err("recipient refused");
            if status == "401 Unauthorized" {
                assert!(matches!(error, Error::SignedOut(_)));
            } else {
                assert!(matches!(error, Error::Hub(_)));
            }
            assert!(!error.to_string().contains("invalid-recipient"));
            requests.join().expect("Hub requests");
        }
    }

    // The password typed on the Network card goes to the Hub with the profile and nowhere else: the file stays free of it.
    #[test]
    fn a_wifi_password_goes_to_the_hub_with_the_profile_and_never_into_the_file() {
        let (hub, requests) = fake_hub(vec![me(), reply("200 OK", "", "{}")]);
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("profile.json");
        let mut profile = ck_admin_core::Profile::template();
        profile.settings.wifi = Some(ck_protocol::Wifi {
            ssid: "venue".to_owned(),
            password: None,
            security: None,
            hidden: false,
        });
        let password = ck_protocol::WifiPassword::new("correct horse battery".to_owned());
        ck_admin_core::save_hub_profile(&hub, &session(), &path, profile, Some(&password))
            .expect("saved");
        let requests = requests.join().expect("Hub requests");
        assert!(requests[1].starts_with("PUT /api/v1/orgs/acm/profiles/"));
        assert!(requests[1].contains("correct horse battery"));
        let file = std::fs::read_to_string(&path).expect("file");
        assert!(!file.contains("correct horse battery"));
    }

    #[test]
    fn says_why_the_hub_would_not_sign_without_echoing_what_it_answered() {
        for (status, words) in [
            ("503 Service Unavailable", "no settings signing key"),
            ("409 Conflict", "another organization"),
            ("429 Too Many Requests", "Too many"),
            ("403 Forbidden", "not permitted to have settings signed"),
        ] {
            let (hub, _requests) = fake_hub(vec![me(), reply(status, "", "fixture-secret-body")]);
            let error = sign_settings(&hub, &session(), b"{}")
                .unwrap_err()
                .to_string();
            assert!(error.contains(words), "{status}: {error}");
            assert!(!error.contains("fixture-secret-body"));
        }
    }

    #[test]
    fn tells_the_hub_the_hash_of_the_settings_it_wrote() {
        let (hub, requests) = fake_hub(vec![me(), reply("204 No Content", "", "")]);
        let stick = ck_protocol::StickId::parse("03c9f556").expect("stick id");
        record_config_hash(&hub, &session(), &stick, &"ab".repeat(32)).expect("recorded");
        let requests = requests.join().expect("Hub requests");
        let (headers, body) = requests[1].split_once("\r\n\r\n").expect("HTTP request");
        assert!(headers.starts_with("POST /api/v1/orgs/acm/config-hashes HTTP/1.1\r\n"));
        assert!(
            headers
                .to_ascii_lowercase()
                .contains("authorization: bearer fixture-admin-session")
        );
        assert_eq!(
            serde_json::from_str::<Value>(body).expect("request"),
            json!({"stick_id": "03c9f556", "sha256": "ab".repeat(32)}),
        );
    }

    #[test]
    fn mints_one_code_with_the_allocated_machine_and_contest_scope() {
        let fixture_code = "ABCD-EFGH-JKLM-NPQR-STUV";
        let (hub, requests) = fake_hub(vec![
            me(),
            reply(
                "201 Created",
                "Cache-Control: no-store\r\n",
                &json!({"code": fixture_code, "expires_at": "2026-11-19T23:00:00Z"}).to_string(),
            ),
        ]);
        let settings = Settings {
            team: "Team A".to_owned(),
            site: "Lab B".to_owned(),
            contest: ck_protocol::Contest {
                name: "Regional Finals".to_owned(),
                ..ck_protocol::Contest::default()
            },
            ..Settings::default()
        };
        let scope = CredentialScope {
            contest_id: "regional-2026".to_owned(),
            valid_from: utc("2026-11-19T22:00:00Z"),
            valid_until: utc("2026-11-20T04:00:00Z"),
        };

        let disk = HardwareId {
            fingerprint: "ab".repeat(32),
            serial_hint: "1234".to_owned(),
        };
        let stick_id =
            ck_protocol::StickId::parse("11111111-2222-4333-8444-555555555555").expect("stick id");
        let minted = mint_enrolment_code(
            &hub,
            &session(),
            &stick_id,
            &settings,
            4,
            Some(&scope),
            Some(&disk),
        )
        .expect("mint enrolment code");
        assert_eq!(minted.code.expose(), fixture_code);
        assert_eq!(minted.expires_at, utc("2026-11-19T23:00:00Z"));
        assert!(!format!("{minted:?}").contains(fixture_code));
        let requests = requests.join().expect("Hub requests");
        let (headers, body) = requests[1].split_once("\r\n\r\n").expect("HTTP request");
        assert!(headers.starts_with("POST /api/v1/orgs/acm/enrolment-codes HTTP/1.1\r\n"));
        assert!(
            headers
                .to_ascii_lowercase()
                .contains("authorization: bearer fixture-admin-session")
        );
        assert_eq!(
            serde_json::from_str::<Value>(body).expect("mint request"),
            json!({"stick_id": stick_id, "team": "Team A", "site": "Lab B",
                "contest": "Regional Finals", "machine_number": 4,
                "credential_scope": scope, "lifetime_minutes": 30 * 24 * 60,
                "hardware": {"fingerprint": "ab".repeat(32), "serial_hint": "1234"}}),
        );
    }

    #[test]
    fn rejects_a_redirect_and_an_invalid_code_without_exposing_the_hub_body() {
        let fixture = "fixture-secret-value";
        for response in [
            reply(
                "307 Temporary Redirect",
                &format!("Location: https://example.test/?secret={fixture}\r\n"),
                "",
            ),
            reply(
                "201 Created",
                "",
                &json!({"code": fixture, "expires_at": "2026-11-19T23:00:00Z"}).to_string(),
            ),
        ] {
            let (hub, _) = fake_hub(vec![response]);
            let stick_id = ck_protocol::StickId::parse("11111111-2222-4333-8444-555555555555")
                .expect("stick id");
            let error = mint_enrolment_code(
                &hub,
                &session(),
                &stick_id,
                &Settings::default(),
                1,
                None,
                None,
            )
            .unwrap_err();
            assert!(!error.to_string().contains(fixture));
        }
    }

    #[test]
    fn only_registered_legacy_sticks_are_pushed_to_hub() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("registry.json");
        let legacy = json!({"sticks": [{"stick_id": "old", "token": "fixture-legacy-key"}]});
        let mut local = legacy.clone();
        local["enrolments"] =
            json!([{ "stick_id": "new", "contest": "Contest", "machine_number": 2 }]);
        std::fs::write(&path, local.to_string()).expect("write registry");
        let (hub, requests) = fake_hub(vec![
            me(),
            reply(
                "200 OK",
                "",
                r#"{"added":1,"already_known":0,"conflicts":[]}"#,
            ),
        ]);
        push_registry_signed_in(&hub, &session(), &path).expect("push legacy registry");
        let requests = requests.join().expect("hub requests");
        let (_, body) = requests[1].split_once("\r\n\r\n").expect("HTTP request");
        assert_eq!(
            serde_json::from_str::<Value>(body).expect("old wire"),
            legacy
        );
    }
}

fn registry_file(dir: &TempDir) -> std::path::PathBuf {
    let path = dir.path().join("ck-registry.json");
    std::fs::write(
        &path,
        r#"{"sticks":[{"stick_id":"s1","token":"0123456789abcdef"}]}"#,
    )
    .expect("write");
    path
}

#[test]
fn logs_in_then_sends_the_registry_with_the_session() {
    let dir = TempDir::new().expect("dir");
    let (hub, handle) = fake_hub(vec![
        reply(
            "200 OK",
            "set-cookie: ck_session=abc123; HttpOnly; Secure\r\n",
            "{}",
        ),
        me(),
        reply(
            "200 OK",
            "",
            r#"{"added":1,"already_known":0,"conflicts":[]}"#,
        ),
    ]);
    let pushed = push_registry(&hub, "ana", "a-long-password", &registry_file(&dir)).expect("push");
    assert_eq!((pushed.added, pushed.already_known), (1, 0));

    let seen = handle.join().expect("hub");
    assert!(seen[0].starts_with("POST /api/v1/login"));
    assert!(seen[0].contains(r#""email": "ana""#), "{}", seen[0]);
    assert!(seen[1].starts_with("GET /api/v1/me"));
    assert!(seen[1].to_lowercase().contains("cookie: ck_session=abc123"));
    assert!(seen[2].starts_with("POST /api/v1/orgs/acm/sticks"));
    assert!(seen[2].to_lowercase().contains("cookie: ck_session=abc123"));
    assert!(seen[2].contains(r#""stick_id":"s1""#));
}

#[test]
fn a_wrong_password_is_reported_and_the_registry_is_not_sent() {
    let dir = TempDir::new().expect("dir");
    let (hub, handle) = fake_hub(vec![reply("401 Unauthorized", "", "{}")]);
    let error = push_registry(&hub, "ana", "nope", &registry_file(&dir)).unwrap_err();
    assert!(error.to_string().contains("refused that name or password"));
    assert_eq!(handle.join().expect("hub").len(), 1);
}

#[test]
fn a_conflict_still_reports_what_was_added() {
    let dir = TempDir::new().expect("dir");
    let (hub, _handle) = fake_hub(vec![
        reply(
            "200 OK",
            "set-cookie: ck_session=abc123; HttpOnly\r\n",
            "{}",
        ),
        me(),
        reply(
            "409 Conflict",
            "",
            r#"{"added":1,"already_known":0,"conflicts":["s2"]}"#,
        ),
    ]);
    let pushed = push_registry(&hub, "ana", "a-long-password", &registry_file(&dir)).expect("push");
    assert_eq!(pushed.conflicts, ["s2"]);
}

#[test]
fn a_password_is_never_sent_over_plain_http_to_another_machine() {
    let dir = TempDir::new().expect("dir");
    let error =
        push_registry("http://hub.example.org", "ana", "pw", &registry_file(&dir)).unwrap_err();
    assert!(matches!(error, Error::Hub(_)));
}

mod signed_in {
    use super::{approved, fake_hub, me, paired, registry_file, reply, start_reply};
    use std::time::Duration;

    use ck_admin_core::{Error, push_registry_signed_in, start_pairing, wait_for_pairing};
    use tempfile::TempDir;

    const QUICK: Duration = Duration::from_millis(10);

    fn waiting() -> String {
        reply("200 OK", "", r#"{"status":"waiting"}"#)
    }

    #[test]
    fn the_hub_gives_a_code_and_the_page_to_type_it_on() {
        let (hub, handle) = fake_hub(vec![start_reply()]);
        let pairing = start_pairing(&hub).expect("pairing");
        assert_eq!(pairing.code, "K7QM-42XP");
        assert_eq!(pairing.url, format!("{hub}/code"));
        // The secret Forge asks with never shows in what can be printed.
        assert!(!format!("{pairing:?}").contains("secret-poll-key"));
        assert!(handle.join().expect("hub")[0].starts_with("POST /api/v1/forge/pairings"));
        assert!(start_pairing("http://hub.example.org").is_err());
    }

    #[test]
    fn a_code_that_cannot_go_into_an_address_is_not_followed() {
        let (hub, _handle) = fake_hub(vec![reply(
            "200 OK",
            "",
            r#"{"code":"X&evil=1","poll_key":"k","expires_in":600}"#,
        )]);
        assert!(start_pairing(&hub).is_err());
    }

    #[test]
    fn a_hub_that_has_no_pairing_is_said_to_be_too_old() {
        let (hub, _handle) = fake_hub(vec![reply("404 Not Found", "", "")]);
        let error = start_pairing(&hub).unwrap_err();
        assert!(error.to_string().contains("too old"));
    }

    #[test]
    fn it_asks_until_the_admin_agrees_and_then_has_the_session() {
        let (hub, handle) = fake_hub(vec![
            start_reply(),
            waiting(),
            waiting(),
            reply(
                "200 OK",
                "",
                r#"{"status":"approved","token":"tok123","email":"ana@example.org","expires_in":43200}"#,
            ),
        ]);
        let pairing = start_pairing(&hub).expect("pairing");
        let session =
            wait_for_pairing(&hub, &pairing, Duration::from_secs(5), QUICK).expect("session");
        assert_eq!(session.email, "ana@example.org");
        assert!(!format!("{session:?}").contains("tok123"));
        let seen = handle.join().expect("hub");
        for poll in &seen[1..] {
            assert!(poll.starts_with("POST /api/v1/forge/pairings/poll"));
            assert!(poll.contains(r#""poll_key": "secret-poll-key""#), "{poll}");
        }
    }

    #[test]
    fn a_refused_or_ended_pairing_says_to_try_again() {
        let (hub, _handle) = fake_hub(vec![start_reply(), reply("410 Gone", "", "{}")]);
        let pairing = start_pairing(&hub).expect("pairing");
        let error = wait_for_pairing(&hub, &pairing, Duration::from_secs(5), QUICK).unwrap_err();
        assert!(error.to_string().contains("refused or ran out of time"));
    }

    #[test]
    fn a_pairing_ends_approved_gone_timed_out_or_cancelled() {
        use ck_admin_core::{PairingEnd, watch_pairing};
        const LONG: Duration = Duration::from_secs(5);
        use std::sync::atomic::AtomicBool;
        let end = |polls: Vec<String>, cancel: bool, wait: Duration| {
            let mut replies = vec![start_reply()];
            replies.extend(polls);
            let (hub, _handle) = fake_hub(replies);
            let pairing = start_pairing(&hub).expect("pairing");
            let cancel = AtomicBool::new(cancel);
            watch_pairing(&hub, &pairing, wait, QUICK, &cancel).expect("end")
        };
        assert!(matches!(
            end(
                vec![waiting(), approved("tok123", "ana@example.org")],
                false,
                LONG
            ),
            PairingEnd::Approved(_)
        ));
        assert!(matches!(
            end(vec![waiting(), reply("410 Gone", "", "{}")], false, LONG),
            PairingEnd::Gone
        ));
        assert!(matches!(
            end(
                (0..100).map(|_| waiting()).collect(),
                false,
                Duration::from_millis(300)
            ),
            PairingEnd::TimedOut
        ));
        // Cancelled before the first poll: the Hub is not asked at all.
        assert!(matches!(end(Vec::new(), true, LONG), PairingEnd::Cancelled));
    }

    #[test]
    fn it_gives_up_when_the_admin_never_agrees() {
        let mut replies = vec![start_reply()];
        replies.extend((0..100).map(|_| waiting()));
        let (hub, _handle) = fake_hub(replies);
        let pairing = start_pairing(&hub).expect("pairing");
        let error =
            wait_for_pairing(&hub, &pairing, Duration::from_millis(300), QUICK).unwrap_err();
        assert!(error.to_string().contains("not finished in time"));
    }

    #[test]
    fn the_code_gives_a_session_that_sends_the_registry_as_a_bearer() {
        let dir = TempDir::new().expect("dir");
        let (hub, handle) = fake_hub(vec![
            start_reply(),
            approved("tok123", "ana@example.org"),
            me(),
            reply(
                "200 OK",
                "",
                r#"{"added":1,"already_known":0,"conflicts":[]}"#,
            ),
        ]);
        let session = paired(&hub);
        assert_eq!(session.email, "ana@example.org");
        assert!(!format!("{session:?}").contains("tok123"));
        let pushed = push_registry_signed_in(&hub, &session, &registry_file(&dir)).expect("push");
        assert_eq!(pushed.added, 1);

        let seen = handle.join().expect("hub");
        assert!(seen[2].starts_with("GET /api/v1/me"));
        assert!(seen[3].starts_with("POST /api/v1/orgs/acm/sticks"));
        for request in &seen[2..] {
            assert!(
                request
                    .to_lowercase()
                    .contains("authorization: bearer tok123")
            );
        }
    }

    #[test]
    fn an_ended_session_says_to_sign_in_again() {
        let dir = TempDir::new().expect("dir");
        let (hub, _handle) = fake_hub(vec![
            start_reply(),
            approved("t", "a@b.c"),
            reply("401 Unauthorized", "", "{}"),
        ]);
        let session = paired(&hub);
        let error = push_registry_signed_in(&hub, &session, &registry_file(&dir)).unwrap_err();
        assert!(matches!(error, Error::SignedOut(text) if text.contains("sign in again")));
    }
}

mod profiles {
    use ck_admin_core::{
        Profile, fetch_profile, list_profiles, load_hub_profile, peek_hub_profile,
        retire_stick_credential, upload_profile,
    };

    use super::{approved, fake_hub, me, paired, reply, start_reply};

    fn signed_in_replies() -> Vec<String> {
        vec![start_reply(), approved("tok123", "a@b.c")]
    }

    #[test]
    fn lists_loads_and_saves_profiles_as_the_signed_in_admin() {
        let mut settings = serde_json::to_value(&Profile::template().settings).expect("json");
        settings["stick_key_window"] = serde_json::json!({
            "valid_from": "2026-11-19T08:00:00Z", "valid_until": "2026-11-19T13:00:00Z"
        });
        let mut replies = signed_in_replies();
        replies.push(me());
        replies.push(reply(
            "200 OK",
            "",
            r#"[{"id":"p1","name":"Round","updated_at":"now"}]"#,
        ));
        replies.push(reply(
            "200 OK",
            "",
            &format!(r#"{{"id":"p1","name":"Round","settings":{settings},"wallpaper":{{"name":"w.png"}}}}"#),
        ));
        replies.push(reply("200 OK", "", "PNGBYTES"));
        replies.push(reply("204 No Content", "", ""));
        let (hub, handle) = fake_hub(replies);

        let session = paired(&hub);
        let list = list_profiles(&hub, &session).expect("list");
        assert_eq!(
            (list[0].id.as_str(), list[0].name.as_str()),
            ("p1", "Round")
        );

        let mut loaded = fetch_profile(&hub, &session, "p1").expect("fetch");
        assert_eq!(loaded.name, "Round");
        assert_eq!(
            loaded
                .stick_key_window
                .as_ref()
                .expect("key window")
                .valid_from,
            "2026-11-19T08:00:00Z"
        );
        let wallpaper = loaded.wallpaper.as_ref().expect("wallpaper");
        assert_eq!(
            (wallpaper.name.as_str(), wallpaper.bytes.as_slice()),
            ("w.png", &b"PNGBYTES"[..])
        );

        loaded.settings.wifi = Some(ck_protocol::Wifi {
            ssid: "venue".to_owned(),
            password: Some(ck_protocol::WifiPassword::new("hunter2-hunter2")),
            security: None,
            hidden: false,
        });
        upload_profile(&hub, &session, "p1", &loaded).expect("upload");
        let seen = handle.join().expect("hub");
        assert!(seen[3].starts_with("GET /api/v1/orgs/acm/profiles "));
        assert!(seen[6].starts_with("PUT /api/v1/orgs/acm/profiles/p1"));
        assert!(
            seen[6].contains("UE5HQllURVM="),
            "wallpaper goes as base64: {}",
            seen[6]
        );
        assert!(seen[6].contains("venue"), "the network name is shared");
        assert!(seen[6].contains("2026-11-19T13:00:00Z"));
        assert!(
            seen[6].contains("hunter2-hunter2"),
            "the Hub keeps the Wi-Fi password encrypted, so it is sent to this PC's Hub"
        );
        assert!(
            seen.iter()
                .skip(2)
                .all(|r| r.to_lowercase().contains("authorization: bearer tok123"))
        );
    }

    #[test]
    fn a_look_at_a_profile_does_not_ask_for_its_wallpaper() {
        let settings = serde_json::to_value(&Profile::template().settings).expect("json");
        let mut replies = signed_in_replies();
        replies.push(me());
        // No reply for a picture: asking for it would fail the request.
        replies.push(reply(
            "200 OK",
            "",
            &format!(r#"{{"id":"p1","name":"Round","settings":{settings},"wallpaper":{{"name":"w.png"}}}}"#),
        ));
        let (hub, handle) = fake_hub(replies);
        let session = paired(&hub);
        let seen = peek_hub_profile(&hub, &session, "p1").expect("peek");
        assert_eq!(seen.name, "Round");
        handle.join().expect("hub");
    }

    #[test]
    fn a_profile_of_the_hub_is_saved_beside_its_wallpaper_and_never_outside_its_folder() {
        let settings = serde_json::to_value(&Profile::template().settings).expect("json");
        let profile_reply = |name: &str| {
            reply(
                "200 OK",
                "",
                &format!(
                    r#"{{"id":"p1","name":"Round","settings":{settings},"wallpaper":{{"name":"{name}"}}}}"#
                ),
            )
        };
        let dir = tempfile::TempDir::new().expect("dir");

        let mut replies = signed_in_replies();
        replies.push(me());
        replies.push(profile_reply("w.png"));
        replies.push(reply("200 OK", "", "PNGBYTES"));
        replies.push(profile_reply("../w.png"));
        replies.push(reply("200 OK", "", "PNGBYTES"));
        replies.push(profile_reply("Contest-Profile.json."));
        replies.push(reply("200 OK", "", "PNGBYTES"));
        let (hub, _handle) = fake_hub(replies);
        let session = paired(&hub);

        let loaded = load_hub_profile(&hub, &session, "p1", dir.path()).expect("load");
        assert_eq!(
            loaded.path,
            dir.path().join("p1").join("contest-profile.json")
        );
        assert_eq!(loaded.profile.hub_id.as_deref(), Some("p1"));
        assert_eq!(
            std::fs::read(dir.path().join("p1").join("w.png")).expect("wallpaper"),
            b"PNGBYTES"
        );
        assert_eq!(Profile::load(&loaded.path).expect("saved").name, "Round");

        assert!(load_hub_profile(&hub, &session, "p1", dir.path()).is_err());
        assert!(!dir.path().join("w.png").exists());
        assert!(load_hub_profile(&hub, &session, "p1", dir.path()).is_err());
        assert_eq!(Profile::load(&loaded.path).expect("kept").name, "Round");
        assert!(load_hub_profile(&hub, &session, "../p1", dir.path()).is_err());
    }

    #[test]
    fn a_saved_profile_that_cannot_be_read_is_not_replaced_by_the_hub_one() {
        let settings = serde_json::to_value(&Profile::template().settings).expect("json");
        let mut replies = signed_in_replies();
        replies.push(me());
        replies.push(reply(
            "200 OK",
            "",
            &format!(r#"{{"id":"p1","name":"Round","settings":{settings}}}"#),
        ));
        let (hub, _handle) = fake_hub(replies);
        let session = paired(&hub);
        let dir = tempfile::TempDir::new().expect("dir");
        let path = dir.path().join("p1").join("contest-profile.json");
        std::fs::create_dir(dir.path().join("p1")).expect("folder");
        // The list of local files is only in this file: the Hub cannot give it back.
        std::fs::write(&path, "{ cut off").expect("damaged");

        assert!(load_hub_profile(&hub, &session, "p1", dir.path()).is_err());
        assert_eq!(std::fs::read(&path).expect("kept"), b"{ cut off");
    }

    #[test]
    fn retiring_a_key_uses_the_signed_in_admin_and_the_exact_stick_id() {
        let mut replies = signed_in_replies();
        replies.push(me());
        replies.push(reply("204 No Content", "", ""));
        let (hub, handle) = fake_hub(replies);
        let session = paired(&hub);
        assert!(retire_stick_credential(&hub, &session, "../another-stick").is_err());
        retire_stick_credential(&hub, &session, "old-stick").expect("retire");
        let seen = handle.join().expect("hub");
        assert!(seen[3].starts_with("DELETE /api/v1/orgs/acm/sticks/old-stick/credential "));
        assert!(
            seen[3]
                .to_lowercase()
                .contains("authorization: bearer tok123")
        );
    }

    #[test]
    fn an_account_with_no_or_several_organizations_is_refused() {
        for (answer, words) in [
            (
                r#"{"organizations":[]}"#,
                "does not belong to any organization",
            ),
            (
                r#"{"organizations":[{"slug":"a"},{"slug":"b"}]}"#,
                "several organizations",
            ),
            (r#"{"organizations":[{"slug":"../x"}]}"#, "cannot use"),
        ] {
            let mut replies = signed_in_replies();
            replies.push(reply("200 OK", "", answer));
            let (hub, _handle) = fake_hub(replies);
            let session = paired(&hub);
            let error = retire_stick_credential(&hub, &session, "old-stick").unwrap_err();
            assert!(error.to_string().contains(words), "{answer}: {error}");
        }
    }

    #[test]
    fn a_viewer_or_an_ended_session_gets_a_plain_answer() {
        let mut replies = signed_in_replies();
        replies.push(me());
        replies.push(reply("403 Forbidden", "", "{}"));
        let (hub, _handle) = fake_hub(replies);
        let session = paired(&hub);
        let error = list_profiles(&hub, &session).unwrap_err();
        assert!(
            error.to_string().contains("not an administrator"),
            "{error}"
        );
    }

    #[test]
    fn an_ended_session_is_a_typed_error_not_a_sentence_to_search() {
        let mut replies = signed_in_replies();
        replies.push(me());
        replies.push(reply("401 Unauthorized", "", "{}"));
        let (hub, _handle) = fake_hub(replies);
        let session = paired(&hub);
        let error = list_profiles(&hub, &session).unwrap_err();
        assert!(
            matches!(error, ck_admin_core::Error::SignedOut(_)),
            "{error}"
        );
    }
}

mod stick_evidence {
    use std::fs::File;
    use std::io::Write;

    use crate::support::StrictDevice;
    use ck_admin_core::{AlignedDisk, Error, HubSession, read_stick_evidence, send_stick_evidence};
    use tempfile::TempDir;

    use super::{fake_hub, me, reply};

    const FIXTURE: &[u8] = include_bytes!("../fixtures/stick-state.img.zst");
    const STICK: &str = "11111111-aaaa-4aaa-8aaa-111111111111";
    const FIRST: &str = "11111111-1111-4111-8111-111111111111.log";
    const LAST: &str = "22222222-2222-4222-8222-222222222222.log";
    // Kept on the stick as `<boot id>-screenshot-1.jpg.age`; the stick uploads it as `screenshot-1.jpg`.
    const PICTURE: &str = "screenshot-1.jpg";

    /// A disk of 4 MiB with one GPT partition named CKSTATE holding an ext4 tree: `var/lib/ck/evidence`
    /// with two logs, one picture (`.jpg.age`), a `.sent` marker and a stray text file. Made with
    /// `sgdisk -n 1:2048:0 -c 1:CKSTATE` and `mkfs.ext4 -d tree`; the files are opaque text, as Forge
    /// never opens them.
    fn stick(dir: &TempDir) -> AlignedDisk<StrictDevice<File>> {
        let path = dir.path().join("stick.img");
        File::create(&path)
            .expect("image")
            .write_all(&zstd::decode_all(FIXTURE).expect("fixture"))
            .expect("write");
        AlignedDisk::new(StrictDevice(File::open(path).expect("open")))
    }

    fn session() -> HubSession {
        HubSession::restore("fixture-bearer".to_owned(), "admin@example.test".to_owned())
    }

    #[test]
    fn reads_the_logs_and_pictures_and_nothing_else() {
        let dir = TempDir::new().expect("dir");
        let found = read_stick_evidence(stick(&dir)).expect("evidence");
        let names: Vec<_> = found.files.iter().map(|f| f.name.as_str()).collect();
        // Logs first; the picture has lost its `.age`; the marker and the stray file are left alone.
        assert_eq!(names, [FIRST, LAST, PICTURE]);
        assert!(found.skipped.is_empty(), "{:?}", found.skipped);
        let last = &found.files[1];
        assert_eq!(last.bytes, b"bGluZSBvZiB0aGUgbGFzdCBib290\n");
        assert_eq!(last.sha256, ck_crypto::sha256_hex(&last.bytes));
        assert!(found.files[2].bytes.starts_with(b"age-encryption.org/v1"));
    }

    #[test]
    fn a_disk_without_a_state_partition_or_a_filesystem_is_refused() {
        let blank = tempfile::tempfile().expect("file");
        blank.set_len(1 << 20).expect("size");
        assert!(read_stick_evidence(AlignedDisk::new(blank)).is_err());
        // A GPT without CKSTATE is not a stick: a base image made by the support code.
        let dir = TempDir::new().expect("dir");
        let image = crate::support::make_image(&dir, "plain.img");
        let plain = AlignedDisk::new(File::open(image).expect("open"));
        let Err(Error::Files(why)) = read_stick_evidence(plain) else {
            panic!("a disk without CKSTATE must be refused");
        };
        assert!(why.contains("CKSTATE"), "{why}");
        // A damaged partition table or filesystem fails, never panics.
        let dir = TempDir::new().expect("dir");
        let mut bytes = zstd::decode_all(FIXTURE).expect("fixture");
        for at in [(2048 * 512 + 1024 + 0x38) as usize, 512 + 8, 1024 + 40] {
            bytes[at] ^= 0xff;
        }
        let path = dir.path().join("broken.img");
        std::fs::write(&path, bytes).expect("write");
        assert!(read_stick_evidence(AlignedDisk::new(File::open(path).expect("open"))).is_err());
    }

    #[test]
    fn uploads_each_file_by_name_with_its_hash_and_reports_a_refusal() {
        let dir = TempDir::new().expect("dir");
        let ok = reply("200 OK", "", r#"{"complete":true}"#);
        let (hub, seen) = fake_hub(vec![
            me(),
            ok.clone(),
            reply("409 Conflict", "", r#"{"error":"other content"}"#),
            ok,
        ]);
        let recovery = send_stick_evidence(&hub, &session(), STICK, stick(&dir)).expect("recovery");
        assert_eq!(recovery.uploaded, [FIRST, PICTURE]);
        assert_eq!(recovery.skipped.len(), 1);
        assert_eq!(recovery.skipped[0].0, LAST);
        let seen = seen.join().expect("requests");
        let (head, body) = seen[1].split_once("\r\n\r\n").expect("request");
        let head = head.to_ascii_lowercase();
        assert!(head.starts_with(&format!(
            "put /api/v1/orgs/acm/sticks/{STICK}/evidence/{FIRST} http/1.1"
        )));
        assert!(head.contains("authorization: bearer fixture-bearer"));
        assert!(head.contains(&format!(
            "x-ck-file-sha256: {}",
            ck_crypto::sha256_hex(body.as_bytes())
        )));
        assert!(head.contains("content-type: application/octet-stream"));
    }

    #[test]
    fn a_signed_out_session_stops_the_upload() {
        let dir = TempDir::new().expect("dir");
        let (hub, _) = fake_hub(vec![me(), reply("401 Unauthorized", "", "")]);
        let Err(Error::SignedOut(_)) = send_stick_evidence(&hub, &session(), STICK, stick(&dir))
        else {
            panic!("a 401 must ask for a new sign-in");
        };
    }
}
