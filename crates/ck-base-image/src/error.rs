use std::io;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("The download was cancelled.")]
    Cancelled,
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: io::Error,
    },
    #[error("There is no image called {0} in the catalog (see `ck-forge image catalog`).")]
    UnknownDistro(String),
    #[error("There is no app called {0} (see `ck-forge image apps`).")]
    UnknownApp(String),
    #[error("The image could not be downloaded: {detail}")]
    Download { url: String, detail: String },
    #[error("The SHA-256 of the download does not match: expected {expected}, got {actual}")]
    Checksum { expected: String, actual: String },
    #[error("Please enter the 64-character SHA-256 from the image download page.")]
    InvalidChecksum,
    #[error("The archive contains an empty image.")]
    EmptyArchive,
    #[error("The expanded image exceeds the 32 GiB limit.")]
    ImageTooLarge,
    #[error("The image is not a supported GPT disk: {0}")]
    DetectionLayout(#[source] ck_image::Error),
    #[error("The image has no supported Linux file system containing an os-release file.")]
    UnknownImage,
    #[error("The Linux file system could not be read: {0}")]
    DetectionFilesystem(#[source] ext4_view::Ext4Error),
    #[error(
        "The Linux file system geometry exceeds the partition or the supported block group limit."
    )]
    DetectionGeometry,
    #[error("The os-release file is not valid: {0}")]
    OsRelease(&'static str),
    #[error("{tool} failed: {detail}")]
    Tool { tool: String, detail: String },
    #[error("The provisioning machine failed: {0}")]
    Provision(String),
    /// QEMU itself died (on Windows the accelerator sometimes does): the disk is in an unknown
    /// state, but a new attempt from the download may work.
    #[error("The provisioning machine stopped unexpectedly: {0}")]
    MachineStopped(String),
    #[error("{0} already exists and will not be replaced.")]
    Exists(String),
    #[error("{0}")]
    Json(#[from] serde_json::Error),
}

impl Error {
    pub fn io(context: impl Into<String>, source: io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }
}
