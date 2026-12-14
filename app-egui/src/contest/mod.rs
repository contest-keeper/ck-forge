//! The pages that choose and edit the profile, and the library of files the Hub offers.

mod files;
mod forms;
pub mod hub_profiles;
mod library;
mod lists;
mod preview;
pub mod profile;

pub use library::Library;
pub use profile::Screen as Page;

/// The tabs of the profile editor.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    General,
    Network,
    Bookmarks,
    Recording,
    Devices,
    Advanced,
}

impl Tab {
    pub const ALL: [Tab; 6] = [
        Tab::General,
        Tab::Network,
        Tab::Bookmarks,
        Tab::Recording,
        Tab::Devices,
        Tab::Advanced,
    ];

    fn at(self) -> usize {
        Self::ALL.iter().position(|tab| *tab == self).unwrap_or(0)
    }

    /// The sub-step after this one; none after the last.
    pub fn next(self) -> Option<Tab> {
        Self::ALL.get(self.at() + 1).copied()
    }

    /// The sub-step before this one; none before the first.
    pub fn prev(self) -> Option<Tab> {
        self.at().checked_sub(1).map(|at| Self::ALL[at])
    }
}

/// What a page asks the window to do.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Open the editor for the chosen profile.
    Edit,
    /// The profile is gone: leave the editor without saving.
    Leave,
}

#[cfg(test)]
mod tests {
    use super::Tab;

    #[test]
    fn the_sub_steps_run_in_order_from_the_first_to_the_last() {
        let mut walked = vec![Tab::General];
        while let Some(next) = walked.last().and_then(|tab| tab.next()) {
            walked.push(next);
        }
        assert!(walked == Tab::ALL);
        assert!(Tab::General.prev().is_none() && Tab::Advanced.next().is_none());
        assert!(
            Tab::Network.prev() == Some(Tab::General)
                && Tab::Bookmarks.prev() == Some(Tab::Network)
        );
    }
}
