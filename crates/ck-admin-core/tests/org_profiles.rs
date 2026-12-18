//! An account with several organizations: profile calls go to the one chosen in Forge. Its own
//! test binary, because the choice is process-wide and would bend the other Hub tests.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::thread;

use ck_admin_core::{
    HubSession, Profile, choose_organization, delete_profile, fetch_profile, list_profiles,
    upload_profile,
};

/// A Hub with two organizations that answers by path and records every request line.
fn hub(seen: Arc<Mutex<Vec<String>>>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let address = format!("http://{}", listener.local_addr().expect("address"));
    let settings = serde_json::to_string(&Profile::template().settings).expect("json");
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.expect("accept");
            let mut buffer = vec![0_u8; 65536];
            let mut got = 0;
            loop {
                got += stream.read(&mut buffer[got..]).expect("read");
                let text = String::from_utf8_lossy(&buffer[..got]).into_owned();
                if let Some((head, body)) = text.split_once("\r\n\r\n") {
                    let length = head
                        .lines()
                        .find_map(|l| {
                            l.to_lowercase()
                                .strip_prefix("content-length: ")?
                                .trim()
                                .parse()
                                .ok()
                        })
                        .unwrap_or(0_usize);
                    if body.len() >= length {
                        break;
                    }
                }
            }
            let text = String::from_utf8_lossy(&buffer[..got]).into_owned();
            let line = text.lines().next().unwrap_or_default().to_owned();
            let route = line.rsplit_once(' ').map_or("", |(route, _)| route);
            let (status, body) = match route {
                "GET /api/v1/me" => (
                    "200 OK",
                    r#"{"organizations":[{"slug":"one"},{"slug":"two"}]}"#.to_owned(),
                ),
                r if r.ends_with("/wallpaper") => ("200 OK", "PNGBYTES".to_owned()),
                r if r.starts_with("DELETE ") && r.contains("/busy") && !r.contains("force") => (
                    "409 Conflict",
                    r#"{"error":"in use","count":1,"contests":["Spring"]}"#.to_owned(),
                ),
                r if r.starts_with("GET ") && r.ends_with("/profiles") => (
                    "200 OK",
                    r#"[{"id":"p1","name":"Round","updated_at":"now"}]"#.to_owned(),
                ),
                r if r.starts_with("GET ") => (
                    "200 OK",
                    format!(
                        r#"{{"id":"p1","name":"Round","settings":{settings},"wallpaper":{{"name":"w.png"}}}}"#
                    ),
                ),
                _ => ("204 No Content", String::new()),
            };
            seen.lock().expect("seen").push(line);
            let reply = format!(
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            stream.write_all(reply.as_bytes()).expect("reply");
        }
    });
    address
}

#[test]
fn profiles_are_listed_read_saved_and_deleted_in_the_chosen_organization() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let hub = hub(Arc::clone(&seen));
    let session = HubSession::restore("tok123".to_owned(), "a@b.c".to_owned());
    let profiles = || {
        seen.lock()
            .expect("seen")
            .iter()
            .filter(|l| l.contains("/profiles"))
            .count()
    };

    // Several organizations and no choice: nothing is sent to a profile route.
    let error = list_profiles(&hub, &session).unwrap_err();
    assert!(error.to_string().contains("choose one"), "{error}");
    assert_eq!(profiles(), 0);

    // A slug that is not a plain name never reaches a URL.
    for hostile in ["../one", "one/../two", "one?x=1", "", "one two"] {
        assert!(choose_organization(Some(hostile)).is_err(), "{hostile}");
    }
    assert_eq!(profiles(), 0);

    choose_organization(Some("two")).expect("choice");
    list_profiles(&hub, &session).expect("list");
    let loaded = fetch_profile(&hub, &session, "p1").expect("fetch");
    upload_profile(&hub, &session, "p1", &loaded).expect("save");
    delete_profile(&hub, &session, "p1", false).expect("delete");
    // A profile that contests use is kept and named; force deletes it.
    let refused = delete_profile(&hub, &session, "busy", false).unwrap_err();
    assert!(refused.to_string().contains("Spring"), "{refused}");
    delete_profile(&hub, &session, "busy", true).expect("forced");
    choose_organization(None).expect("cleared");

    let lines = seen.lock().expect("seen").clone();
    let lines: Vec<&str> = lines
        .iter()
        .map(String::as_str)
        .filter(|l| l.contains("/profiles"))
        .collect();
    let expected = [
        "GET /api/v1/orgs/two/profiles HTTP/1.1",
        "GET /api/v1/orgs/two/profiles/p1 HTTP/1.1",
        "GET /api/v1/orgs/two/profiles/p1/wallpaper HTTP/1.1",
        "PUT /api/v1/orgs/two/profiles/p1 HTTP/1.1",
        "DELETE /api/v1/orgs/two/profiles/p1 HTTP/1.1",
        "DELETE /api/v1/orgs/two/profiles/busy HTTP/1.1",
        "DELETE /api/v1/orgs/two/profiles/busy?force=true HTTP/1.1",
    ];
    assert_eq!(lines, expected);
}
