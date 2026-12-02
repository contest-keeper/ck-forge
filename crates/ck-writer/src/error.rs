use std::io;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{context}: {source}")]
    Io {
        context: String,
        #[source]
        source: io::Error,
    },
    #[error("The disks could not be listed: {0}")]
    Listing(String),
    #[error("Disk {0} was not found.")]
    NoSuchDisk(u32),
    #[error("Disk {number} is {reason}, so it will not be written.")]
    Refused { number: u32, reason: String },
    #[error(
        "Disk {number} holds {disk} bytes, but the image is {image} bytes. Please use a larger stick."
    )]
    TooSmall { number: u32, disk: u64, image: u64 },
    #[error("Disk {number} could not be prepared: {detail}")]
    Prepare { number: u32, detail: String },
    #[error(
        "Writing was cancelled, so the stick is only partly written and must be written again."
    )]
    Cancelled,
    #[error("The image is empty.")]
    EmptyImage,
    #[error(
        "This is a compressed download. Please import it in Forge, or use `ck-forge image import` first."
    )]
    CompressedImage,
    #[error("{0}")]
    Thin(String),
    #[error(
        "The data read back from the target does not match what was written (written {written}, read back {read_back})."
    )]
    Mismatch { written: String, read_back: String },
}

impl Error {
    pub(crate) fn io(context: impl Into<String>, source: io::Error) -> Self {
        Self::Io {
            context: context.into(),
            source,
        }
    }
}
