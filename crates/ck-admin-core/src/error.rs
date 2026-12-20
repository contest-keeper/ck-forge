use std::fmt::Write as _;
use std::io;

use ck_protocol::{Problem, StickId};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: io::Error,
    },
    #[error("The file {path} is not valid: {source}")]
    Json {
        path: String,
        #[source]
        source: serde_json::Error,
    },
    #[error("No profile was found at {0}.")]
    ProfileMissing(String),
    #[error("The profile has the following problems: {}", join(.0))]
    InvalidProfile(Vec<Problem>),
    #[error("The validity window of the stick key cannot be used: {0}")]
    InvalidStickKeyWindow(&'static str),
    #[error("Please create a new stick image to change the contest or validity window of the key.")]
    StickRekeyRequired,
    #[error("Stick {0} is already in the registry.")]
    DuplicateStick(StickId),
    #[error("{0}")]
    Image(#[from] ck_image::Error),
    #[error("{0}")]
    Writer(#[from] ck_writer::Error),
    #[error("{0}")]
    BaseImage(#[from] ck_base_image::Error),
    #[error("{0}")]
    Hub(String),
    /// The Hub said 401: the saved sign-in is over, and the admin must sign in again.
    #[error("{0}")]
    SignedOut(String),
    /// The Hub refused to delete a profile that contests still start from (409).
    #[error("{} contest(s) start from this profile: {}.", .0.len(), .0.join(", "))]
    ProfileInUse(Vec<String>),
    #[error("This organization has no such stick.")]
    NoSuchStick,
    #[error(
        "There is no Wi-Fi network to assign a password to. Please set one in the profile or provide --wifi-ssid."
    )]
    NoWifiNetwork,
    #[error("The wallpaper cannot be used: {0}")]
    Wallpaper(String),
    #[error("{0}")]
    Files(String),
    #[error("The image has no settings yet (there is no ck/config.json on its EFI partition).")]
    ImageNotConfigured,
    #[error("The settings on the image are not valid: {0}")]
    ImageSettingsUnreadable(serde_json::Error),
    #[error("This base image does not support first-boot enrolment.")]
    EnrolmentUnsupported,
    #[error(
        "This image accepts only settings signed by the Hub. Please sign in to the Hub in Keeper Forge to write sticks from it."
    )]
    SignedSettingsRequired,
    #[error("The Hub could not sign the settings: {0}")]
    Signing(String),
    #[error(
        "This image uses first-boot enrolment. Please build a new image to change its settings."
    )]
    EnrolmentImage,
    #[error("The contest has no more machine numbers available for enrolment.")]
    EnrolmentNumbersExhausted,
    #[error("The image has conflicting enrolment settings.")]
    AmbiguousImageConfig,
    #[error(
        "This image belongs to stick {0}. If it were written to several sticks, they would all share its ID and secret, and the Hub could not tell them apart. Please create one image per stick, or write a plain base image to several sticks."
    )]
    ImageForOneStick(String),
}

impl Error {
    pub fn io(context: impl Into<String>, source: io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }

    /// Plain words for the admin: one bullet per problem with a profile, one line for anything else.
    #[must_use]
    pub fn message(&self) -> String {
        match self {
            Self::InvalidProfile(problems) => {
                let mut text = "The profile has the following problems:".to_owned();
                for problem in problems {
                    let _ = write!(text, "\n- {problem}");
                }
                text
            }
            other => other.to_string(),
        }
    }
}

fn join(problems: &[Problem]) -> String {
    problems
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("; ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_lists_each_profile_problem_on_its_own_line() {
        let error = Error::InvalidProfile(vec![
            Problem::HeartbeatIntervalZero,
            Problem::ComputerNameUnusable,
        ]);
        assert_eq!(
            error.message(),
            format!(
                "The profile has the following problems:\n- {}\n- {}",
                Problem::HeartbeatIntervalZero,
                Problem::ComputerNameUnusable
            )
        );
        assert_eq!(
            Error::NoWifiNetwork.message(),
            Error::NoWifiNetwork.to_string()
        );
    }
}
