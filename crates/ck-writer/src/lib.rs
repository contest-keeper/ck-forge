//! Writes a stick image to a USB stick, safely, and checks the result by reading it back.
//!
//! The target is either a disk (`\\.\PhysicalDriveN` on Windows) or a plain file. A file needs no
//! administrator rights, which is how the write and the check are tested without a stick.

mod backend;
mod disk;
mod error;
mod gpt;
mod macos;
mod process;
pub mod thin;
#[cfg(any(windows, test))]
mod windows;
mod write;

pub use disk::{Disk, list_disks, prepare_disk};
pub use error::Error;
pub use process::{powershell_command, without_console_window};
pub use write::{
    Cancelled, Phase, Written, check_images, disk_path, write_disk_images,
    write_disk_images_cancellable, write_image, write_image_cancellable, write_image_to_all,
    write_images,
};
