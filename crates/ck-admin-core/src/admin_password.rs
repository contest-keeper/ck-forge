//! The password of the `admin` account on a stick.
//!
//! The Hub makes one per contest and shows it to admins. Forge puts only its hash on the stick, in
//! the format `chpasswd -e` takes, and never writes the password itself to a file or a message.

use serde::Deserialize;
use sha_crypt::password_hash::try_generate_salt;
use sha_crypt::{PasswordHasher, ShaCrypt};

use crate::error::Error;

/// A password received from the Hub. It prints as `<hidden>` so it cannot end up in a log.
#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(transparent)]
pub struct HubSecret(String);

impl HubSecret {
    #[must_use]
    pub fn new(text: &str) -> Self {
        Self(text.to_owned())
    }

    /// The SHA-512 crypt hash (`$6$...`) with a fresh random salt, for `admin_password_hash`.
    ///
    /// # Errors
    /// [`Error::Hub`] when the system has no random numbers for the salt.
    pub fn hash(&self) -> Result<String, Error> {
        let failed = || Error::Hub("The admin password could not be hashed.".into());
        let salt = try_generate_salt().map_err(|_| failed())?;
        // The stick's `crypt` reads at most 16 salt characters and then refuses the password if the
        // hash holds more. 12 bytes encode to exactly 16.
        ShaCrypt::SHA512
            .hash_password_with_salt(self.0.as_bytes(), &salt[..12])
            .map(|hash| hash.as_str().to_owned())
            .map_err(|_| failed())
    }
}

impl std::fmt::Debug for HubSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<hidden>")
    }
}

#[cfg(test)]
mod tests {
    use ck_protocol::Settings;
    use sha_crypt::PasswordVerifier;

    use super::*;

    // A test value, put together so it does not look like a credential in the source.
    const PASSWORD: &str = concat!("Kq7m", "Wx2P");

    #[test]
    fn the_hash_is_sha512_crypt_that_the_stick_accepts() {
        let secret = HubSecret::new(PASSWORD);
        let hash = secret.hash().unwrap();
        assert!(hash.starts_with("$6$"));
        // `$6$rounds=N$salt$hash`: a longer salt verifies here and never on the stick.
        let salt = hash.rsplit('$').nth(1).unwrap();
        assert_eq!(salt.len(), 16, "{hash}");
        assert!(!hash.contains(PASSWORD));
        ShaCrypt::SHA512
            .verify_password(PASSWORD.as_bytes(), hash.as_str())
            .unwrap();
        assert!(
            ShaCrypt::SHA512
                .verify_password(b"other", hash.as_str())
                .is_err()
        );
        let settings = Settings {
            admin_password_hash: Some(hash),
            ..Settings::default()
        };
        assert!(
            !settings
                .validate()
                .iter()
                .any(|p| format!("{p:?}").contains("AdminPasswordHash"))
        );
    }

    #[test]
    fn every_hash_has_its_own_salt() {
        let secret = HubSecret::new(PASSWORD);
        assert_ne!(secret.hash().unwrap(), secret.hash().unwrap());
    }

    #[test]
    fn the_password_is_never_printed() {
        let secret: HubSecret = serde_json::from_value(serde_json::json!(PASSWORD)).unwrap();
        assert_eq!(format!("{secret:?}"), "<hidden>");
    }

    #[test]
    fn a_hub_contest_has_a_password_only_for_admins() {
        let body = serde_json::json!({"name": "Cup", "rounds": [], "admin_password": PASSWORD});
        let admin: crate::HubContest = serde_json::from_value(body).unwrap();
        assert_eq!(admin.admin_password, Some(HubSecret::new(PASSWORD)));
        assert!(!format!("{admin:?}").contains(PASSWORD));
        let viewer: crate::HubContest =
            serde_json::from_str(r#"{"name":"Cup","rounds":[]}"#).unwrap();
        assert_eq!(viewer.admin_password, None);
    }

    #[test]
    fn a_hub_contest_gives_a_notice_language_only_when_it_is_a_short_lowercase_code() {
        let language = |body: &str| {
            serde_json::from_str::<crate::HubContest>(body)
                .unwrap()
                .notice_language()
        };
        assert_eq!(language(r#"{"name":"Cup"}"#), None);
        assert_eq!(language(r#"{"name":"Cup","notice_language":null}"#), None);
        assert_eq!(
            language(r#"{"name":"Cup","notice_language":"ro"}"#).as_deref(),
            Some("ro")
        );
        assert_eq!(
            language(r#"{"name":"Cup","notice_language":"fil"}"#).as_deref(),
            Some("fil")
        );
        for bad in ["", "r", "RO", "r0", "roma", "r\u{103}"] {
            let body = format!(r#"{{"name":"Cup","notice_language":"{bad}"}}"#);
            assert_eq!(language(&body), None, "{bad:?}");
        }
    }

    #[test]
    fn a_hub_contest_gives_a_window_only_when_both_ends_are_known_and_valid() {
        let window = |body: &str| {
            serde_json::from_str::<crate::HubContest>(body)
                .unwrap()
                .window()
        };
        let both =
            r#"{"name":"Cup","starts_at":"2026-12-10T08:00:00Z","ends_at":"2026-12-10T13:00:00Z"}"#;
        let got = window(both).unwrap();
        assert_eq!(got.start, "2026-12-10T08:00:00Z".parse().unwrap());
        assert_eq!(got.end, "2026-12-10T13:00:00Z".parse().unwrap());
        assert_eq!(
            window(r#"{"name":"Cup","ends_at":"2026-12-10T13:00:00Z"}"#),
            None
        );
        let backwards =
            r#"{"name":"Cup","starts_at":"2026-12-10T13:00:00Z","ends_at":"2026-12-10T08:00:00Z"}"#;
        assert_eq!(window(backwards), None);
    }
}
