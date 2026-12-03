//! The password of the `admin` account on a stick.
//!
//! The Hub makes one per contest and shows it to admins. Forge puts only its hash on the stick, in
//! the format `chpasswd -e` takes, and never writes the password itself to a file or a message.

use serde::Deserialize;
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
        ShaCrypt::SHA512
            .hash_password(self.0.as_bytes())
            .map(|hash| hash.as_str().to_owned())
            .map_err(|_| Error::Hub("The admin password could not be hashed.".into()))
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

    #[test]
    fn the_hash_is_sha512_crypt_that_the_stick_accepts() {
        let secret = HubSecret::new("Kq7mWx2P");
        let hash = secret.hash().unwrap();
        assert!(hash.starts_with("$6$"));
        assert!(!hash.contains("Kq7mWx2P"));
        ShaCrypt::SHA512
            .verify_password(b"Kq7mWx2P", hash.as_str())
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
        let secret = HubSecret::new("Kq7mWx2P");
        assert_ne!(secret.hash().unwrap(), secret.hash().unwrap());
    }

    #[test]
    fn the_password_is_never_printed() {
        let secret: HubSecret = serde_json::from_str("\"Kq7mWx2P\"").unwrap();
        assert_eq!(format!("{secret:?}"), "<hidden>");
    }

    #[test]
    fn a_hub_contest_has_a_password_only_for_admins() {
        let admin: crate::HubContest =
            serde_json::from_str(r#"{"name":"Cup","rounds":[],"admin_password":"Kq7mWx2P"}"#)
                .unwrap();
        assert_eq!(admin.admin_password, Some(HubSecret::new("Kq7mWx2P")));
        assert!(!format!("{admin:?}").contains("Kq7mWx2P"));
        let viewer: crate::HubContest =
            serde_json::from_str(r#"{"name":"Cup","rounds":[]}"#).unwrap();
        assert_eq!(viewer.admin_password, None);
    }
}
