//! The languages of the window. One catalogue per language in `app-egui/i18n`; English is the source
//! and the default. To add a language: copy `en.json`, translate it, and add it to `LANGUAGES` with
//! its plural rule.

use std::collections::HashMap;
use std::fmt::Display;
use std::sync::OnceLock;
#[cfg(not(test))]
use std::sync::atomic::{AtomicUsize, Ordering};

pub struct Language {
    pub code: &'static str,
    catalogue: &'static str,
    /// The form of a counted text for `n`: `one`, `few` or `other`, as the catalogue spells them.
    plural: fn(u64) -> &'static str,
}

/// Every language the window offers, English first. Settings lists them in this order.
pub const LANGUAGES: [Language; 2] = [
    Language {
        code: "en",
        catalogue: include_str!("../i18n/en.json"),
        plural: |n| if n == 1 { "one" } else { "other" },
    },
    Language {
        code: "ro",
        catalogue: include_str!("../i18n/ro.json"),
        // 1 stick; 0, 2 to 19 (and 101 to 119 …) stick-uri; 20 and up "de stick-uri".
        plural: |n| match n % 100 {
            _ if n == 1 => "one",
            _ if n == 0 => "few",
            1..=19 => "few",
            _ => "other",
        },
    },
];

/// The chosen language, an index into `LANGUAGES`. Global, not per window: workers on other
/// threads write texts too.
#[cfg(not(test))]
static CURRENT: AtomicUsize = AtomicUsize::new(0);

#[cfg(not(test))]
fn current() -> usize {
    CURRENT.load(Ordering::Relaxed)
}

#[cfg(not(test))]
fn choose(lang: usize) {
    CURRENT.store(lang, Ordering::Relaxed);
}

// Per thread in tests: each test draws on its own thread, so one that switches to Romanian leaves
// the others in English.
#[cfg(test)]
thread_local! {
    static CURRENT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn current() -> usize {
    CURRENT.get()
}

#[cfg(test)]
fn choose(lang: usize) {
    CURRENT.set(lang);
}

fn catalogues() -> &'static [HashMap<String, String>] {
    static ALL: OnceLock<Vec<HashMap<String, String>>> = OnceLock::new();
    ALL.get_or_init(|| {
        LANGUAGES
            .iter()
            .map(|language| {
                serde_json::from_str(language.catalogue)
                    .expect("a catalogue is a flat JSON object of strings")
            })
            .collect()
    })
}

/// The language with this code, or English for an unknown one.
pub fn index_of(code: &str) -> usize {
    LANGUAGES
        .iter()
        .position(|language| language.code == code)
        .unwrap_or(0)
}

pub fn set(code: &str) {
    choose(index_of(code));
}

/// A number with one decimal, written the language's way: 1.5 in English, 1,5 in Romanian.
pub fn tenths(tenths: u64) -> String {
    format!("{}{}{}", tenths / 10, tr("lang.decimal"), tenths % 10)
}

/// The language's own name, in that language ("Română").
pub fn name(code: &str) -> &'static str {
    lookup(index_of(code), "lang.name")
}

/// A key missing in a language shows English, then the key itself; the catalogue test keeps both
/// from happening.
fn lookup(lang: usize, key: &str) -> &'static str {
    let all = catalogues();
    all[lang]
        .get(key)
        .or_else(|| all[0].get(key))
        .map_or_else(|| leak(key), String::as_str)
}

/// Only reached for a key no catalogue has, which the catalogue test rules out.
fn leak(key: &str) -> &'static str {
    Box::leak(key.to_owned().into_boxed_str())
}

/// One pass over the text, so a value that itself holds `{name}` (a profile called "{path}") is
/// shown as typed and never filled.
fn fill(text: &str, vars: &[(&str, &dyn Display)]) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let value = after.find('}').and_then(|close| {
            let name = &after[..close];
            let found = vars.iter().find(|(key, _)| *key == name);
            found.map(|(_, value)| (close, value.to_string()))
        });
        if let Some((close, value)) = value {
            out.push_str(&value);
            rest = &after[close + 1..];
        } else {
            out.push('{');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// The text of `key` in the chosen language.
pub fn tr(key: &str) -> &'static str {
    lookup(current(), key)
}

/// The text of `key` with its `{name}` placeholders filled.
pub fn trf(key: &str, vars: &[(&str, &dyn Display)]) -> String {
    fill(tr(key), vars)
}

/// A counted text: `key.one`, `key.few` or `key.other` by the language's plural rule; `{n}` is the
/// count.
pub fn trn(key: &str, n: u64, vars: &[(&str, &dyn Display)]) -> String {
    counted(current(), key, n, vars)
}

fn counted(lang: usize, key: &str, n: u64, vars: &[(&str, &dyn Display)]) -> String {
    let form = format!("{key}.{}", (LANGUAGES[lang].plural)(n));
    let text = if catalogues()[lang].contains_key(&form) {
        lookup(lang, &form)
    } else {
        lookup(lang, &format!("{key}.other"))
    };
    let mut all: Vec<(&str, &dyn Display)> = vec![("n", &n)];
    all.extend_from_slice(vars);
    fill(text, &all)
}

#[cfg(test)]
mod tests;
