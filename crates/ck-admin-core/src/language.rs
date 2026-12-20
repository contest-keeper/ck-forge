//! The programming language of a contest. Its code is saved in the profile (`language`), and the
//! language brings its own bookmarks: the online reference.

use ck_protocol::{Bookmark, Settings};

/// A language the admin can choose, and the bookmarks it adds.
pub struct Language {
    /// What the profile stores, as `Settings::language`.
    pub code: &'static str,
    pub name: &'static str,
    /// Title and address; the addresses are the ones `ck-protocol` accepts for a bookmark.
    pub bookmarks: &'static [(&'static str, &'static str)],
}

/// The languages, the first one is the default for a new profile.
pub const LANGUAGES: [Language; 1] = [Language {
    code: "cpp",
    name: "C++",
    bookmarks: &[
        // No offline bookmark: offline docs come as docs, and a ck-os older than ck-protocol #115
        // refuses the whole settings file over a file:// bookmark.
        ("C++ reference", "https://en.cppreference.com"),
    ],
}];

fn find(code: Option<&str>) -> Option<&'static Language> {
    LANGUAGES
        .iter()
        .find(|language| Some(language.code) == code)
}

/// The name shown for a code; a code this Forge does not know is shown as it is.
#[must_use]
pub fn language_name(code: &str) -> String {
    find(Some(code)).map_or_else(|| code.to_owned(), |language| language.name.to_owned())
}

/// The tag of a bookmark in the list: the language's name when the language brought it, else
/// "Added".
#[must_use]
pub fn bookmark_tag(language: Option<&str>, url: &str) -> &'static str {
    match find(language) {
        Some(language) if language.bookmarks.iter().any(|(_, u)| *u == url) => language.name,
        _ => "Added",
    }
}

/// Chooses the language: the old language's bookmarks go, the new one's come, and the bookmarks
/// the admin added stay. A bookmark the new language shares with the old one stays where it is.
pub fn set_language(settings: &mut Settings, code: Option<&str>) {
    let (old, new) = (find(settings.language.as_deref()), find(code));
    settings.language = new.map(|language| language.code.to_owned());
    let branding = &mut settings.branding;
    if let Some(old) = old {
        let kept = |url: &str| new.is_some_and(|n| n.bookmarks.iter().any(|(_, u)| *u == url));
        branding
            .bookmarks
            .retain(|b| kept(&b.url) || !old.bookmarks.iter().any(|(_, url)| *url == b.url));
        if let Some(home) = &branding.home_page
            && !branding.bookmarks.iter().any(|b| b.url == *home)
            && old.bookmarks.iter().any(|(_, url)| url == home)
        {
            branding.home_page = None;
        }
    }
    for (title, url) in new.into_iter().flat_map(|n| n.bookmarks) {
        if !branding.bookmarks.iter().any(|b| b.url == *url) {
            branding.bookmarks.push(Bookmark {
                title: (*title).to_owned(),
                url: (*url).to_owned(),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_language_brings_its_bookmarks_and_takes_them_away() {
        let mut settings = Settings::default();
        settings.branding.bookmarks.push(Bookmark {
            title: "Mine".to_owned(),
            url: "https://example.org".to_owned(),
        });
        set_language(&mut settings, Some("cpp"));
        assert_eq!(settings.language.as_deref(), Some("cpp"));
        let urls = |s: &Settings| -> Vec<String> {
            s.branding.bookmarks.iter().map(|b| b.url.clone()).collect()
        };
        assert_eq!(urls(&settings).len(), 2);
        assert!(settings.validate().is_empty(), "{:?}", settings.validate());
        assert!(urls(&settings).iter().all(|u| !u.starts_with("file:")));
        // Choosing it again adds nothing twice.
        set_language(&mut settings, Some("cpp"));
        assert_eq!(urls(&settings).len(), 2);
        let tags: Vec<&str> = (settings.branding.bookmarks.iter())
            .map(|b| bookmark_tag(settings.language.as_deref(), &b.url))
            .collect();
        assert_eq!(tags, ["Added", "C++"]);
        settings.branding.home_page = Some("https://en.cppreference.com".to_owned());
        set_language(&mut settings, None);
        assert_eq!(settings.language, None);
        assert_eq!(urls(&settings), ["https://example.org"]);
        assert_eq!(settings.branding.home_page, None);
    }
}
