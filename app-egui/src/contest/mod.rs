//! The pages that choose and edit the profile, and the library of files the Hub offers.

mod files;
mod forms;
pub mod hub_profiles;
mod library;
mod preview;
pub mod profile;

pub use library::Library;
pub use profile::Screen as Page;

/// The tabs of the profile editor.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    General,
    Branding,
    Network,
    Recording,
    Advanced,
}

/// What a page asks the window to do.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Open the editor for the chosen profile.
    Edit,
    /// The profile is gone: leave the editor without saving.
    Leave,
}
