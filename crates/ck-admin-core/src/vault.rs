//! Keeps the Hub sign-in between runs, in the Windows Credential Manager or the macOS Keychain.
//! Other systems keep nothing: the admin signs in again each time. The window and the command line
//! share the entry.

use crate::error::Error;
use crate::hub::HubSession;

#[cfg(any(windows, target_os = "macos"))]
mod store {
    use super::HubSession;

    fn entry() -> Option<keyring::Entry> {
        keyring::Entry::new("Keeper Forge", &super::account(crate::HUB_URL)).ok()
    }

    pub fn save(session: &HubSession) {
        let value = format!("{}\n{}", session.email, session.token());
        if let Some(entry) = entry()
            && entry.set_password(&value).is_err()
        {
            // Not being able to save only means signing in again next time. But the entry must not
            // keep the account of an earlier sign-in, which the next start would restore.
            let _ = entry.delete_credential();
        }
    }

    pub fn load() -> Option<HubSession> {
        let value = entry()?.get_password().ok()?;
        let (email, token) = value.split_once('\n')?;
        Some(HubSession::restore(token.to_owned(), email.to_owned()))
    }

    pub fn forget() {
        if let Some(entry) = entry() {
            let _ = entry.delete_credential();
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod store {
    use super::HubSession;

    pub fn save(_: &HubSession) -> bool {
        false
    }
    pub fn load() -> Option<HubSession> {
        None
    }
    pub fn forget() {}
}

use std::sync::Mutex;

/// The vault entry of one Hub. A develop build and a release share the computer's vault, and a
/// session must never be sent to a Hub other than the one that gave it.
#[cfg(any(windows, target_os = "macos", test))]
fn account(hub: &str) -> String {
    format!("hub-session {hub}")
}

/// What this run knows of the saved session: not asked yet (`None`), or the answer of the vault, as
/// the account and the secret. Asking the macOS Keychain shows a permission question for each read
/// to a program that is not signed by a developer, so the vault is read once and not for every
/// request to the Hub.
type Known = Option<Option<(String, String)>>;
static KNOWN: Mutex<Known> = Mutex::new(None);

/// The saved session, read from the vault the first time and then kept in memory.
pub fn load() -> Option<HubSession> {
    load_with(&KNOWN, store::load)
}

fn load_with(
    known: &Mutex<Known>,
    read: impl FnOnce() -> Option<HubSession>,
) -> Option<HubSession> {
    let mut known = known.lock().ok()?;
    let held = known.get_or_insert_with(|| {
        read().map(|session| (session.email.clone(), session.token().to_owned()))
    });
    held.as_ref()
        .map(|(email, token)| HubSession::restore(token.clone(), email.clone()))
}

/// Saves the session in the vault and keeps it in memory: a vault that refuses it still leaves the
/// admin signed in until the program ends.
pub fn save(session: &HubSession) {
    if let Ok(mut known) = KNOWN.lock() {
        store::save(session);
        *known = Some(Some((session.email.clone(), session.token().to_owned())));
    } else {
        store::save(session);
    }
}

/// Forgets the session, in the vault and in memory.
pub fn forget() {
    store::forget();
    if let Ok(mut known) = KNOWN.lock() {
        *known = Some(None);
    }
}

/// Drops the saved session when the Hub says that `session` ended, so the next request asks to
/// sign in. A newer sign-in that was saved while the request ran stays: only the session that
/// produced the error is forgotten.
pub fn forget_ended<T>(session: &HubSession, result: Result<T, Error>) -> Result<T, Error> {
    forget_ended_with(result, || forget_if_current(session.token()))
}

fn forget_if_current(token: &str) {
    forget_if_current_with(&KNOWN, token, store::load, store::forget);
}

fn forget_if_current_with(
    known: &Mutex<Known>,
    token: &str,
    read: impl FnOnce() -> Option<HubSession>,
    erase: impl FnOnce(),
) {
    // The lock is held through the vault write, so a sign-in cannot be saved between the check and the delete.
    let Ok(mut known) = known.lock() else {
        return;
    };
    let current = known
        .get_or_insert_with(|| read().map(|s| (s.email.clone(), s.token().to_owned())))
        .as_ref()
        .is_some_and(|(_, held)| held == token);
    if current {
        erase();
        *known = Some(None);
    }
}

fn forget_ended_with<T>(result: Result<T, Error>, drop_session: impl FnOnce()) -> Result<T, Error> {
    if matches!(result, Err(Error::SignedOut(_))) {
        drop_session();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_vault_is_asked_once_and_the_answer_is_kept() {
        let known = Mutex::new(None);
        let mut asked = 0;
        for _ in 0..3 {
            let session = load_with(&known, || {
                asked += 1;
                Some(HubSession::restore("secret".to_owned(), "a@b.c".to_owned()))
            });
            assert_eq!(session.expect("session").email, "a@b.c");
        }
        assert_eq!(asked, 1);
    }

    #[test]
    fn a_newer_sign_in_survives_the_end_of_an_older_session() {
        let known = Mutex::new(Some(Some(("b@b.c".to_owned(), "new".to_owned()))));
        let mut erased = false;
        forget_if_current_with(&known, "old", || None, || erased = true);
        assert!(!erased, "the newer session was deleted");
        assert!(
            known
                .lock()
                .expect("lock")
                .as_ref()
                .is_some_and(Option::is_some)
        );
        forget_if_current_with(&known, "new", || None, || erased = true);
        assert!(erased);
    }

    #[test]
    fn each_hub_has_its_own_entry() {
        assert_ne!(
            account("https://hub.contestkeeper.com"),
            account("https://hub.dev.contestkeeper.com")
        );
    }

    #[test]
    fn an_empty_vault_is_asked_only_once_too() {
        let known = Mutex::new(None);
        let mut asked = 0;
        for _ in 0..3 {
            assert!(
                load_with(&known, || {
                    asked += 1;
                    None
                })
                .is_none()
            );
        }
        assert_eq!(asked, 1);
    }

    #[test]
    fn forget_ended_drops_session_only_on_signed_out() {
        let mut dropped = 0;
        assert_eq!(forget_ended_with(Ok(42), || dropped += 1).unwrap(), 42);
        assert_eq!(dropped, 0);

        let other = forget_ended_with::<()>(Err(Error::Hub("offline".to_owned())), || {
            dropped += 1;
        });
        assert!(matches!(other, Err(Error::Hub(_))));
        assert_eq!(dropped, 0);

        let ended = forget_ended_with::<()>(Err(Error::SignedOut("expired".to_owned())), || {
            dropped += 1;
        });
        assert!(matches!(ended, Err(Error::SignedOut(_))));
        assert_eq!(dropped, 1);
    }
}
